// SPDX-License-Identifier: CC0-1.0

//! The whole shared-EFS Fargate chain a client drives, from the file system it creates to the
//! teardown it ends with.
//!
//! RULE under test: **every stage of that chain reaches a state the client can act on.** The
//! file system, its mount target and its access point reach `available`; each `RunTask`
//! placement reaches `STOPPED` carrying `stopCode`, `startedAt`/`stoppedAt`, its own `awsvpc`
//! attachment and its container's `lastStatus` and `exitCode`; each container's standard
//! output is delivered by its `awslogs` driver to the configured group; the
//! `efsVolumeConfiguration` volume is ONE namespace, so a task placed after an earlier task
//! STOPPED reads the earlier task's bytes back and a `readOnly: true` mount point serves the
//! read while the kernel refuses the write with EROFS (`Read-only file system`) and leaves the
//! bytes as they were; and the services then REPORT what the chain built — Amazon EFS meters
//! the bytes the file system holds and lists exactly its own access points, and the stored
//! revision echoes the `efsVolumeConfiguration` it was registered with, member for member —
//! after which every resource deletes and no read reports it.
//!
//! Member and doc source: `smithy_query(query="shape", shape="EFSVolumeConfiguration")` —
//! `fileSystemId` ("the Amazon EFS file system ID to use"), `transitEncryption`, and
//! `authorizationConfig`, whose `accessPointId` is "the Amazon EFS access point ID to use" —
//! `smithy_query(query="shape", shape="MountPoint")` for `readOnly` ("if this value is `true`,
//! the container has read-only access to the volume"), `smithy_query(query="shape",
//! shape="Container")` for `exitCode` ("the exit code returned from the container"), and
//! `smithy_query(query="shape", shape="FileSystemSize")` for `Value` ("the latest known
//! metered size (in bytes) of data stored in the file system").
//!
//! What this suite drives that the other shared-EFS suites do not. The four arms themselves are
//! pinned by [`crate::ecs_efs_volume_mounts`], [`crate::ecs_efs_shared_volume_handover`] and
//! [`crate::ecs_read_only_mount_write_refusal`], and the metering by
//! [`crate::ecs_efs_metered_size`]; what none of them reaches is the END of the chain — the
//! HAND-OVER ORDER a client reads off the task records (`stoppedAt` of one arm before
//! `startedAt` of the next), the revision's own echo of the volume configuration the mounts
//! were made through, and the teardown that must leave nothing behind — nor its beginning: the
//! network is a route table this suite ASSOCIATES with the task's subnet rather than the VPC's
//! main one, the launch roles are the scoped ones the chain creates (the task role's EFS grant
//! conditioned on the access point it mounts through), the service-linked role Amazon ECS
//! places Fargate tasks under exists, and the image is pinned by DIGEST rather than by tag.
//!
//! Nothing here sleeps for a span: every wait polls its CONDITION until a generous deadline.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call below is signed for, and the zone the subnet and the mount target
/// live in.
const REGION: &str = "us-west-2";

/// The cluster the arms run in, the one container of every revision, and where the file system
/// is mounted inside it.
const CLUSTER: &str = "efsscenario";
const CONTAINER: &str = "app";
const MOUNT_PATH: &str = "/mnt/shared";

/// The image the containers start from, addressed by DIGEST — a reference to content rather
/// than to a release, which is the form the recorded chain pins its image with. The bytes are
/// any well-formed `sha256:<64 hex>`: nothing is fetched from the reference, since what runs is
/// the program each launch's own container override states.
const IMAGE: &str = "public.ecr.aws/docker/library/busybox@sha256:\
                     3fbc632167424a6d997e74f52b878d7cc478225cffac6bc977eedfe51c7f4e79";

/// The log group the containers deliver to, and the `awslogs-stream-prefix` their log
/// configuration names — the first segment of the stream each container delivers to.
const LOG_GROUP: &str = "/emulator/ecs/efs-scenario";
const STREAM_PREFIX: &str = "efs";

/// The bytes the first arm writes, and the line the second arm appends.
const MARKER: &str = "scenario-marker-0123456789";
const APPENDED_LINE: &str = "B-APPEND";

/// The text the kernel's EROFS is reported with. Spelled out here rather than imported from the
/// implementation, so a wrong wording there cannot make this suite pass.
const READ_ONLY_FILE_SYSTEM: &str = "Read-only file system";

/// How long a poll keeps looking before it calls a state the emulator owes unreached, and how
/// long it leaves between looks. Generous on purpose: the wait ends on the CONDITION, and the
/// deadline is only there so a state that is never reached fails this suite instead of hanging
/// it.
const DEADLINE: Duration = Duration::from_secs(120);
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(100);

/// The services the chain spans, every one of them on ONE shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_efs_magnolioapiservice_v20150201::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_ecs_amazonec2containerservicev20141113::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router
}

fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}\
         /aws4_request, SignedHeaders=host, Signature=0000"
    )
}

fn parsed(payload: &[u8]) -> Value {
    if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(payload)
            .unwrap_or_else(|_| json!({ "__unparsed": String::from_utf8_lossy(payload) }))
    }
}

/// One `awsJson1_1` call, answered with its status and parsed body.
async fn rpc(
    router: &MultiServiceRouter,
    signing_name: &str,
    target_prefix: &str,
    operation: &str,
    body: Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(
            serde_json::to_vec(&body).expect("the test body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, parsed(response.body()))
}

/// One Amazon ECS call that must answer 200.
async fn ecs(router: &MultiServiceRouter, case: &str, operation: &str, body: Value) -> Value {
    let (status, answer) = rpc(
        router,
        "ecs",
        "AmazonEC2ContainerServiceV20141113",
        operation,
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ecs {operation} must answer 200, got {status} with {answer}"
    );
    answer
}

/// One CloudWatch Logs call, answered with its status and parsed body.
async fn logs(router: &MultiServiceRouter, operation: &str, body: Value) -> (u16, Value) {
    rpc(router, "logs", "Logs_20140328", operation, body).await
}

/// One Amazon EFS call — `restJson1`, so a METHOD and a PATH rather than a target header.
async fn efs(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!(
            "https://elasticfilesystem.{REGION}.amazonaws.com{path}"
        ))
        .header("host", format!("elasticfilesystem.{REGION}.amazonaws.com"))
        .header("authorization", authorization("elasticfilesystem"));
    let bytes = match &body {
        Some(value) => {
            builder = builder.header("content-type", "application/json");
            Bytes::from(serde_json::to_vec(value).expect("the test body serializes"))
        }
        None => Bytes::new(),
    };
    let request = builder.body(bytes).expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, parsed(response.body()))
}

/// One form-wire call, answered with its status and XML body.
async fn form(
    router: &MultiServiceRouter,
    signing_name: &str,
    host: &str,
    version: &str,
    action: &str,
    parameters: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={version}");
    for (name, value) in parameters {
        body.push('&');
        body.push_str(&crate::query_wire::form_encode(name));
        body.push('=');
        body.push_str(&crate::query_wire::form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", host)
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// One Amazon EC2 call that must answer 200, answered with its XML body.
async fn ec2(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    parameters: &[(&str, &str)],
) -> String {
    let (status, body) = form(
        router,
        "ec2",
        &format!("ec2.{REGION}.amazonaws.com"),
        "2016-11-15",
        action,
        parameters,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ec2 {action} must answer 200, got {status} with {body}"
    );
    body
}

/// One IAM call that must answer 200, answered with its XML body.
async fn iam(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    parameters: &[(&str, &str)],
) -> String {
    let (status, body) = form(
        router,
        "iam",
        "iam.amazonaws.com",
        "2010-05-08",
        action,
        parameters,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: iam {action} must answer 200, got {status} with {body}"
    );
    body
}

/// A VPC with one subnet whose OWN route table — associated with that subnet rather than the
/// VPC's main one — sends `0.0.0.0/0` to an internet gateway, which is the path a task given a
/// public address fetches its image over. Answers the subnet and the security group both the
/// task's interface and the mount target are placed with.
async fn network(router: &MultiServiceRouter, case: &str) -> (String, String) {
    let vpc = crate::query_wire::element(
        &ec2(router, case, "CreateVpc", &[("CidrBlock", "10.71.0.0/16")]).await,
        "vpcId",
    );
    let subnet = crate::query_wire::element(
        &ec2(
            router,
            case,
            "CreateSubnet",
            &[
                ("VpcId", &vpc),
                ("CidrBlock", "10.71.1.0/24"),
                ("AvailabilityZone", &format!("{REGION}a")),
            ],
        )
        .await,
        "subnetId",
    );
    let gateway = crate::query_wire::element(
        &ec2(router, case, "CreateInternetGateway", &[]).await,
        "internetGatewayId",
    );
    ec2(
        router,
        case,
        "AttachInternetGateway",
        &[("InternetGatewayId", &gateway), ("VpcId", &vpc)],
    )
    .await;
    let table = crate::query_wire::element(
        &ec2(router, case, "CreateRouteTable", &[("VpcId", &vpc)]).await,
        "routeTableId",
    );
    ec2(
        router,
        case,
        "AssociateRouteTable",
        &[("RouteTableId", &table), ("SubnetId", &subnet)],
    )
    .await;
    ec2(
        router,
        case,
        "CreateRoute",
        &[
            ("RouteTableId", &table),
            ("DestinationCidrBlock", "0.0.0.0/0"),
            ("GatewayId", &gateway),
        ],
    )
    .await;
    let group = crate::query_wire::element(
        &ec2(
            router,
            case,
            "CreateSecurityGroup",
            &[
                ("VpcId", &vpc),
                ("GroupName", "efs-scenario-tasks"),
                ("GroupDescription", "the tasks and the mount target"),
            ],
        )
        .await,
        "groupId",
    );
    (subnet, group)
}

/// One role Amazon ECS's own task principal may assume, carrying `document` as its only inline
/// policy. Answers its ARN.
async fn role(router: &MultiServiceRouter, case: &str, name: &str, document: &Value) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "ecs-tasks.amazonaws.com" },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let created = iam(
        router,
        case,
        "CreateRole",
        &[("RoleName", name), ("AssumeRolePolicyDocument", &trust)],
    )
    .await;
    iam(
        router,
        case,
        "PutRolePolicy",
        &[
            ("RoleName", name),
            ("PolicyName", "the-calls-this-role-makes"),
            ("PolicyDocument", &document.to_string()),
        ],
    )
    .await;
    crate::query_wire::element(&created, "Arn")
}

/// Look again at `read` until `holds` answers true, and answer the body that satisfied it.
///
/// The CONDITION is what is waited on — a state the clock owes is reached when it is reached,
/// never at a time this suite measures — and the deadline only turns a state that is never
/// reached into a failure.
async fn polled<Read, Fut>(case: &str, what: &str, mut read: Read, holds: impl Fn(&Value) -> bool) -> Value
where
    Read: FnMut() -> Fut,
    Fut: std::future::Future<Output = Value>,
{
    let deadline = Instant::now() + DEADLINE;
    loop {
        let body = read().await;
        if holds(&body) {
            return body;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {what} was never reached, last read {body}"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// The `LifeCycleState` one Amazon EFS read reports for the first record of `member`.
fn life_cycle_state(body: &Value, member: &str) -> Option<String> {
    body[member][0]["LifeCycleState"]
        .as_str()
        .map(str::to_string)
}

/// The stream the `awslogs` driver delivers one container of one task to:
/// `<prefix>/<container name>/<task id>`, the naming that driver's own documentation states.
fn stream_of(task_arn: &str) -> String {
    let task_id = task_arn.rsplit('/').next().unwrap_or_default();
    format!("{STREAM_PREFIX}/{CONTAINER}/{task_id}")
}

/// The value a delivered line `NAME=<value>` carries, and `None` when no line names it.
fn reported(lines: &[String], name: &str) -> Option<String> {
    lines
        .iter()
        .find_map(|line| line.strip_prefix(&format!("{name}=")))
        .map(str::to_string)
}

/// The `networkInterfaceId` an `awsvpc` task's own attachment carries.
fn attached_interface(task: &Value) -> Option<String> {
    task["attachments"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .flat_map(|attachment| attachment["details"].as_array().cloned().unwrap_or_default())
        .find_map(|detail| {
            (detail["name"].as_str() == Some("networkInterfaceId"))
                .then(|| detail["value"].as_str().unwrap_or_default().to_string())
        })
}

/// The `efsVolumeConfiguration` of the first volume of a projected revision.
fn efs_configuration(definition: &Value) -> Value {
    definition["volumes"][0]["efsVolumeConfiguration"].clone()
}

/// The volume configuration every revision of the chain mounts the file system through.
fn volume(file_system_id: &str, access_point_id: &str) -> Value {
    json!({
        "name": "shared",
        "efsVolumeConfiguration": {
            "fileSystemId": file_system_id,
            "transitEncryption": "ENABLED",
            "authorizationConfig": { "accessPointId": access_point_id, "iam": "ENABLED" },
        },
    })
}

/// One revision of the chain: `family`, mounting `volume` at [`MOUNT_PATH`] with `read_only`,
/// delivering through `awslogs` and naming NO program — every arm sends its own.
fn revision(
    family: &str,
    read_only: bool,
    execution_role: &str,
    task_role: &str,
    volume: &Value,
) -> Value {
    json!({
        "family": family,
        "networkMode": "awsvpc",
        "cpu": "256",
        "memory": "512",
        "executionRoleArn": execution_role,
        "taskRoleArn": task_role,
        "requiresCompatibilities": ["FARGATE"],
        "volumes": [volume],
        "containerDefinitions": [{
            "name": CONTAINER,
            "image": IMAGE,
            "essential": true,
            "mountPoints": [{
                "sourceVolume": "shared",
                "containerPath": MOUNT_PATH,
                "readOnly": read_only,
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
    })
}

/// What one arm of the chain leaves behind for the assertions below.
struct Ran {
    task_arn: String,
    task: Value,
    lines: Vec<String>,
}

/// RULE, over the whole chain: every stage of it reaches a state the client can act on, the
/// mount is one namespace with its read-only arm refused, and the services then report what the
/// chain built and let it be torn down.
///
/// The rows differ along what the rule generalises over: whether the mount point is read-only,
/// and what the program does through it (create a file and report its own size and mode, read
/// the earlier task's bytes back and append to them, read through a read-only mount and have
/// its append refused, read the whole file afterwards). Each arm is placed only once the arm
/// before it has STOPPED, which is what makes the hand-over a hand-over.
#[tokio::test]
async fn the_shared_file_system_chain_reaches_a_verdict() {
    let router = emulator();
    let case = "the shared file system chain";

    let (subnet, group) = network(&router, case).await;

    // The file system, its mount target in the task's subnet with the task's own security
    // group, and the access point the mount is made through — each polled to `available` the
    // way a client does.
    let (status, created) = efs(
        &router,
        "POST",
        "/2015-02-01/file-systems",
        Some(json!({
            "CreationToken": "efs-scenario",
            "Encrypted": true,
            "PerformanceMode": "generalPurpose",
            "ThroughputMode": "bursting",
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateFileSystem must answer 201, got {status} with {created}"
    );
    let file_system = created["FileSystemId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no FileSystemId in {created}"))
        .to_string();
    let file_system_arn = created["FileSystemArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no FileSystemArn in {created}"))
        .to_string();
    polled(
        case,
        "the file system reaching available",
        || async {
            efs(
                &router,
                "GET",
                &format!("/2015-02-01/file-systems?FileSystemId={file_system}"),
                None,
            )
            .await
            .1
        },
        |body| life_cycle_state(body, "FileSystems").as_deref() == Some("available"),
    )
    .await;

    let (status, mount_target) = efs(
        &router,
        "POST",
        "/2015-02-01/mount-targets",
        Some(json!({
            "FileSystemId": file_system,
            "SubnetId": subnet,
            "SecurityGroups": [group],
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateMountTarget must answer 200, got {status} with {mount_target}"
    );
    let mount_target_id = mount_target["MountTargetId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no MountTargetId in {mount_target}"))
        .to_string();
    polled(
        case,
        "the mount target reaching available",
        || async {
            efs(
                &router,
                "GET",
                &format!("/2015-02-01/mount-targets?FileSystemId={file_system}"),
                None,
            )
            .await
            .1
        },
        |body| life_cycle_state(body, "MountTargets").as_deref() == Some("available"),
    )
    .await;

    let (status, point) = efs(
        &router,
        "POST",
        "/2015-02-01/access-points",
        Some(json!({
            "FileSystemId": file_system,
            "ClientToken": "efs-scenario-access-point",
            "PosixUser": { "Uid": 1000, "Gid": 1000 },
            "RootDirectory": {
                "Path": "/data",
                "CreationInfo": { "OwnerUid": 1000, "OwnerGid": 1000, "Permissions": "0755" },
            },
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateAccessPoint must answer 200, got {status} with {point}"
    );
    let access_point = point["AccessPointId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no AccessPointId in {point}"))
        .to_string();
    let access_point_arn = point["AccessPointArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no AccessPointArn in {point}"))
        .to_string();
    polled(
        case,
        "the access point reaching available",
        || async {
            efs(
                &router,
                "GET",
                &format!("/2015-02-01/access-points?AccessPointId={access_point}"),
                None,
            )
            .await
            .1
        },
        |body| life_cycle_state(body, "AccessPoints").as_deref() == Some("available"),
    )
    .await;

    // The principals the chain gives the task: the EXECUTION role Amazon ECS pulls the image
    // and opens the log stream as, and the TASK role the mount is made as — its Amazon EFS
    // grant scoped to the file system and conditioned on the access point it goes through.
    let execution_role = role(
        &router,
        case,
        "efsscenarioexec",
        &json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Action": [
                    "ecr:GetAuthorizationToken",
                    "ecr:BatchCheckLayerAvailability",
                    "ecr:GetDownloadUrlForLayer",
                    "ecr:BatchGetImage",
                    "logs:CreateLogStream",
                    "logs:PutLogEvents",
                ],
                "Resource": "*",
            }],
        }),
    )
    .await;
    let task_role = role(
        &router,
        case,
        "efsscenariotask",
        &json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Action": ["elasticfilesystem:ClientMount", "elasticfilesystem:ClientWrite"],
                "Resource": file_system_arn,
                "Condition": {
                    "StringEquals": { "elasticfilesystem:AccessPointArn": access_point_arn },
                },
            }],
        }),
    )
    .await;

    // The service-linked role Amazon ECS places Fargate tasks under, the cluster and the log
    // group the containers deliver to.
    iam(
        &router,
        case,
        "CreateServiceLinkedRole",
        &[("AWSServiceName", "ecs.amazonaws.com")],
    )
    .await;
    ecs(&router, case, "CreateCluster", json!({ "clusterName": CLUSTER })).await;
    let (status, group_created) = logs(
        &router,
        "CreateLogGroup",
        json!({ "logGroupName": LOG_GROUP }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateLogGroup must answer 200, got {status} with {group_created}"
    );

    // The two revisions, identical but for `mountPoints[0].readOnly`.
    let mounted = volume(&file_system, &access_point);
    for (family, read_only) in [("efsscenariorw", false), ("efsscenarioro", true)] {
        ecs(
            &router,
            case,
            "RegisterTaskDefinition",
            revision(family, read_only, &execution_role, &task_role, &mounted),
        )
        .await;
    }

    // (the arm, the revision it runs, the program the launch overrides its container with)
    let arms: [(&str, &str, String); 4] = [
        (
            "a write through a read-write mount",
            "efsscenariorw",
            format!(
                "set -e; echo \"$MARKER\" > {MOUNT_PATH}/payload; sync; \
                 echo \"A-SIZE=$(wc -c < {MOUNT_PATH}/payload)\"; \
                 echo \"A-MODE=$(ls -l {MOUNT_PATH}/payload | cut -c1-10)\"; echo A-DONE"
            ),
        ),
        (
            "a later task reading the same file system",
            "efsscenariorw",
            format!(
                "set -e; echo \"B-SAW=$(cat {MOUNT_PATH}/payload)\"; \
                 echo {APPENDED_LINE} >> {MOUNT_PATH}/payload; echo B-DONE"
            ),
        ),
        (
            "a write refused by a read-only mount",
            "efsscenarioro",
            format!(
                "echo \"C-READ=$(tr \"\\n\" \"|\" < {MOUNT_PATH}/payload)\"; \
                 if echo x 2>/tmp/err >> {MOUNT_PATH}/payload; then echo C-WROTE; \
                 else echo \"C-DENIED-ERR=$(tr \"\\n\" \" \" < /tmp/err)\"; fi; echo C-DONE"
            ),
        ),
        (
            "the content the refused write left behind",
            "efsscenariorw",
            format!("echo \"D-CONTENT=$(tr \"\\n\" \"|\" < {MOUNT_PATH}/payload)\"; echo D-DONE"),
        ),
    ];

    let mut ran: Vec<Ran> = Vec::new();
    for (arm, family, program) in &arms {
        let launched = ecs(
            &router,
            arm,
            "RunTask",
            json!({
                "cluster": CLUSTER,
                "taskDefinition": family,
                "launchType": "FARGATE",
                "count": 1,
                "networkConfiguration": {
                    "awsvpcConfiguration": {
                        "subnets": [subnet.clone()],
                        "securityGroups": [group.clone()],
                        "assignPublicIp": "ENABLED",
                    },
                },
                "overrides": {
                    "containerOverrides": [{
                        "name": CONTAINER,
                        "command": ["sh", "-c", program],
                        "environment": [{ "name": "MARKER", "value": MARKER }],
                    }],
                },
            }),
        )
        .await;
        let task_arn = launched["tasks"][0]["taskArn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {arm:?}: expected RunTask to place a task, {launched}"))
            .to_string();

        // The terminal, fully attributed state a client polls for.
        let task = polled(
            arm,
            "the task reaching STOPPED",
            || async {
                ecs(
                    &router,
                    arm,
                    "DescribeTasks",
                    json!({ "cluster": CLUSTER, "tasks": [task_arn.clone()] }),
                )
                .await["tasks"][0]
                    .clone()
            },
            |task| task["lastStatus"].as_str() == Some("STOPPED"),
        )
        .await;
        assert_eq!(
            task["stopCode"].as_str(),
            Some("EssentialContainerExited"),
            "case {arm:?}: expected the stop of a task whose essential container ended, got {task}"
        );
        assert!(
            task["startedAt"].is_number() && task["stoppedAt"].is_number(),
            "case {arm:?}: expected the task to report when it started and stopped, got {task}"
        );
        assert_eq!(
            (
                task["containers"][0]["lastStatus"].as_str(),
                task["containers"][0]["exitCode"].as_i64(),
            ),
            (Some("STOPPED"), Some(0)),
            "case {arm:?}: expected the container to report that it ran and exited 0, got {task}"
        );
        let interface = attached_interface(&task).unwrap_or_else(|| {
            panic!("case {arm:?}: expected the awsvpc attachment to carry its interface, {task}")
        });
        assert!(
            interface.starts_with("eni-"),
            "case {arm:?}: expected an interface of the account's own, got {interface:?}"
        );

        let (status, read) = logs(
            &router,
            "GetLogEvents",
            json!({
                "logGroupName": LOG_GROUP,
                "logStreamName": stream_of(&task_arn),
                "startFromHead": true,
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {arm:?}: GetLogEvents must answer 200, got {status} with {read}"
        );
        let lines: Vec<String> = read["events"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|event| event["message"].as_str().map(str::to_string))
            .collect();
        ran.push(Ran {
            task_arn,
            task,
            lines,
        });
    }

    // Each arm is its OWN task, on its own interface, and each was placed only after the one
    // before it had stopped — which is the hand-over the shared read below is a read of.
    for (first, second) in [(0, 1), (1, 2), (2, 3)] {
        let (earlier, later) = (&ran[first], &ran[second]);
        assert_ne!(
            earlier.task_arn, later.task_arn,
            "expected every placement to be its own task, got {:?} and {:?}",
            earlier.task_arn, later.task_arn
        );
        assert_ne!(
            attached_interface(&earlier.task),
            attached_interface(&later.task),
            "expected every awsvpc task to hold its own interface, got {:?} and {:?}",
            earlier.task,
            later.task
        );
        let stopped = earlier.task["stoppedAt"].as_f64();
        let started = later.task["startedAt"].as_f64();
        assert!(
            stopped.is_some_and(|stopped| started.is_some_and(|started| stopped < started)),
            "expected arm {first} to have stopped before arm {second} started, got \
             stoppedAt {stopped:?} and startedAt {started:?}"
        );
    }

    // The WRITER: the file it created holds the marker and the newline `echo` ended it with,
    // and a long listing reports a regular writable file.
    let writer = &ran[0].lines;
    let expected_size = (MARKER.len() + 1).to_string();
    let size = reported(writer, "A-SIZE");
    assert_eq!(
        size.as_deref(),
        Some(expected_size.as_str()),
        "case {:?}: expected A-SIZE={expected_size} from the container's own wc, got {size:?} in \
         {writer:?}",
        arms[0].0
    );
    let mode = reported(writer, "A-MODE");
    assert!(
        mode.as_deref().is_some_and(|mode| mode.starts_with("-rw")),
        "case {:?}: expected A-MODE to report a regular writable file, got {mode:?} in {writer:?}",
        arms[0].0
    );
    assert!(
        writer.iter().any(|line| line == "A-DONE"),
        "case {:?}: expected the writing program to run to its end, got {writer:?}",
        arms[0].0
    );

    // The READER of the next task: the first task's exact bytes, out of one namespace.
    let reader = &ran[1].lines;
    assert_eq!(
        reported(reader, "B-SAW").as_deref(),
        Some(MARKER),
        "case {:?}: expected the second task to read the first task's bytes, got {reader:?}",
        arms[1].0
    );
    assert!(
        reader.iter().any(|line| line == "B-DONE"),
        "case {:?}: expected the reading program to run to its end, got {reader:?}",
        arms[1].0
    );

    // The READ-ONLY arm: the read answers the current content, the write is refused with the
    // kernel's EROFS, and the write is never reported as done.
    let refused = &ran[2].lines;
    let both_lines = format!("{MARKER}|{APPENDED_LINE}|");
    assert_eq!(
        reported(refused, "C-READ").as_deref(),
        Some(both_lines.as_str()),
        "case {:?}: expected the read through the read-only mount to answer the volume's bytes, \
         got {refused:?}",
        arms[2].0
    );
    let denial = reported(refused, "C-DENIED-ERR");
    assert!(
        denial
            .as_deref()
            .is_some_and(|text| text.contains(READ_ONLY_FILE_SYSTEM)),
        "case {:?}: expected the refused write to be reported with {READ_ONLY_FILE_SYSTEM:?}, got \
         {denial:?} in {refused:?}",
        arms[2].0
    );
    assert!(
        !refused.iter().any(|line| line == "C-WROTE"),
        "case {:?}: the refused write must not be reported as done, got {refused:?}",
        arms[2].0
    );

    // The CONFIRMATION: the volume holds what the writer and the reader left, and nothing of
    // the refused write.
    let checked = &ran[3].lines;
    assert_eq!(
        reported(checked, "D-CONTENT").as_deref(),
        Some(both_lines.as_str()),
        "case {:?}: expected the volume to hold the writer's and the reader's lines and nothing \
         of the refused write, got {checked:?}",
        arms[3].0
    );

    // What the services REPORT about the chain: the metered bytes, the file system's own access
    // points, and the volume configuration each stored revision was registered with.
    let stored = i64::try_from(MARKER.len() + 1 + APPENDED_LINE.len() + 1)
        .expect("a file of a few dozen bytes");
    let metered = polled(
        case,
        "the file system metering the bytes it holds",
        || async {
            efs(
                &router,
                "GET",
                &format!("/2015-02-01/file-systems?FileSystemId={file_system}"),
                None,
            )
            .await
            .1
        },
        |body| body["FileSystems"][0]["SizeInBytes"]["Value"].as_i64() == Some(stored),
    )
    .await;
    assert!(
        metered["FileSystems"][0]["SizeInBytes"]["Timestamp"].is_number(),
        "case {case:?}: expected the metered size to carry when it was determined, got {metered}"
    );

    let (status, points) = efs(
        &router,
        "GET",
        &format!("/2015-02-01/access-points?FileSystemId={file_system}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeAccessPoints must answer 200, got {status} with {points}"
    );
    let listed: Vec<String> = points["AccessPoints"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|point| point["AccessPointId"].as_str().map(str::to_string))
        .collect();
    assert_eq!(
        listed,
        vec![access_point.clone()],
        "case {case:?}: expected the file system to list exactly its one access point, got \
         {points}"
    );

    for family in ["efsscenariorw", "efsscenarioro"] {
        let described = ecs(
            &router,
            case,
            "DescribeTaskDefinition",
            json!({ "taskDefinition": family }),
        )
        .await;
        assert_eq!(
            efs_configuration(&described["taskDefinition"]),
            mounted["efsVolumeConfiguration"],
            "case {case:?}: expected {family} to echo the volume configuration it was \
             registered with, got {described}"
        );
    }

    // And the TEARDOWN: every resource the chain created deletes, after which no read reports
    // it.
    let (status, deleted) = efs(
        &router,
        "DELETE",
        &format!("/2015-02-01/mount-targets/{mount_target_id}"),
        None,
    )
    .await;
    assert_eq!(
        status, 204,
        "case {case:?}: DeleteMountTarget must answer 204, got {status} with {deleted}"
    );
    polled(
        case,
        "the mount target being gone",
        || async {
            efs(
                &router,
                "GET",
                &format!("/2015-02-01/mount-targets?FileSystemId={file_system}"),
                None,
            )
            .await
            .1
        },
        |body| body["MountTargets"].as_array().is_some_and(|all| all.is_empty()),
    )
    .await;
    let (status, deleted) = efs(
        &router,
        "DELETE",
        &format!("/2015-02-01/access-points/{access_point}"),
        None,
    )
    .await;
    assert_eq!(
        status, 204,
        "case {case:?}: DeleteAccessPoint must answer 204, got {status} with {deleted}"
    );
    let (status, deleted) = efs(
        &router,
        "DELETE",
        &format!("/2015-02-01/file-systems/{file_system}"),
        None,
    )
    .await;
    assert_eq!(
        status, 204,
        "case {case:?}: DeleteFileSystem must answer 204, got {status} with {deleted}"
    );
    let gone = polled(
        case,
        "the file system being gone",
        || async {
            let (status, body) = efs(
                &router,
                "GET",
                &format!("/2015-02-01/file-systems?FileSystemId={file_system}"),
                None,
            )
            .await;
            json!({ "status": status, "body": body })
        },
        |read| read["status"].as_u64() == Some(404),
    )
    .await;
    assert_eq!(
        gone["body"]["ErrorCode"].as_str(),
        Some("FileSystemNotFound"),
        "case {case:?}: expected the deleted file system to be reported absent, got {gone}"
    );

    for family in ["efsscenariorw:1", "efsscenarioro:1"] {
        let deregistered = ecs(
            &router,
            case,
            "DeregisterTaskDefinition",
            json!({ "taskDefinition": family }),
        )
        .await;
        assert_eq!(
            deregistered["taskDefinition"]["status"].as_str(),
            Some("INACTIVE"),
            "case {case:?}: expected {family} to be deregistered, got {deregistered}"
        );
    }
    let (status, log_group_deleted) = logs(
        &router,
        "DeleteLogGroup",
        json!({ "logGroupName": LOG_GROUP }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DeleteLogGroup must answer 200, got {status} with {log_group_deleted}"
    );
    let (status, remaining) = logs(
        &router,
        "DescribeLogGroups",
        json!({ "logGroupNamePrefix": LOG_GROUP }),
    )
    .await;
    assert_eq!(
        (status, remaining["logGroups"].as_array().map(Vec::len)),
        (200, Some(0)),
        "case {case:?}: expected the deleted log group to be gone, got {status} with {remaining}"
    );
    let deleted_cluster = ecs(
        &router,
        case,
        "DeleteCluster",
        json!({ "cluster": CLUSTER }),
    )
    .await;
    assert_eq!(
        deleted_cluster["cluster"]["status"].as_str(),
        Some("INACTIVE"),
        "case {case:?}: expected the cluster to be deleted, got {deleted_cluster}"
    );
}

/// One row of the echo table: a volume configuration a revision is registered with, and the
/// mount point's `readOnly` beside it.
struct Echo {
    case: &'static str,
    configuration: Value,
    read_only: bool,
}

/// RULE: a stored revision reports the `efsVolumeConfiguration` it was registered with, member
/// for member — the file system, the transit encryption, the port, the root directory and the
/// authorization configuration's access point and IAM setting — and nothing it was not given.
///
/// The rows span the forms that configuration takes: with and without an access point, with and
/// without the IAM setting, transit encryption on, off and omitted, a transit encryption port,
/// and a root directory both at `/` (which "will enforce the path set on the EFS access point")
/// and at a subtree of its own.
#[tokio::test]
async fn a_stored_revision_echoes_its_efs_volume_configuration() {
    let router = emulator();
    let rows = vec![
        Echo {
            case: "an access point with IAM authorization, as the shared-volume chain mounts it",
            configuration: json!({
                "fileSystemId": "fs-0123456789abcdef0",
                "transitEncryption": "ENABLED",
                "authorizationConfig": { "accessPointId": "fsap-0123456789abcdef0",
                                         "iam": "ENABLED" },
            }),
            read_only: false,
        },
        Echo {
            case: "an access point with no IAM setting of its own",
            configuration: json!({
                "fileSystemId": "fs-00000000000000001",
                "transitEncryption": "ENABLED",
                "authorizationConfig": { "accessPointId": "fsap-00000000000000001" },
            }),
            read_only: true,
        },
        Echo {
            case: "IAM authorization with no access point",
            configuration: json!({
                "fileSystemId": "fs-00000000000000002",
                "transitEncryption": "ENABLED",
                "authorizationConfig": { "iam": "ENABLED" },
            }),
            read_only: false,
        },
        Echo {
            case: "an access point reached on a transit encryption port",
            configuration: json!({
                "fileSystemId": "fs-00000000000000003",
                "transitEncryption": "ENABLED",
                "transitEncryptionPort": 2049,
                "authorizationConfig": { "accessPointId": "fsap-00000000000000003",
                                         "iam": "DISABLED" },
            }),
            read_only: true,
        },
        Echo {
            case: "the root the access point enforces, named as the model allows",
            configuration: json!({
                "fileSystemId": "fs-00000000000000004",
                "rootDirectory": "/",
                "transitEncryption": "ENABLED",
                "authorizationConfig": { "accessPointId": "fsap-00000000000000004" },
            }),
            read_only: false,
        },
        Echo {
            case: "a subtree of the file system, with transit encryption off",
            configuration: json!({
                "fileSystemId": "fs-00000000000000005",
                "rootDirectory": "/payloads",
                "transitEncryption": "DISABLED",
            }),
            read_only: true,
        },
        Echo {
            case: "the file system alone, with no transit encryption member at all",
            configuration: json!({ "fileSystemId": "fs-00000000000000006" }),
            read_only: false,
        },
    ];

    for (index, row) in rows.into_iter().enumerate() {
        let family = format!("efsecho{index}");
        let volume = json!({ "name": "shared", "efsVolumeConfiguration": row.configuration });
        let registered = ecs(
            &router,
            row.case,
            "RegisterTaskDefinition",
            revision(
                &family,
                row.read_only,
                "arn:aws:iam::000000000000:role/none",
                "arn:aws:iam::000000000000:role/none",
                &volume,
            ),
        )
        .await;
        let described = ecs(
            &router,
            row.case,
            "DescribeTaskDefinition",
            json!({ "taskDefinition": family }),
        )
        .await;

        for (operation, definition) in [
            ("RegisterTaskDefinition", &registered["taskDefinition"]),
            ("DescribeTaskDefinition", &described["taskDefinition"]),
        ] {
            let reported = efs_configuration(definition);
            assert_eq!(
                reported,
                volume["efsVolumeConfiguration"],
                "case {case:?}: expected {operation} to echo the volume configuration it was \
                 registered with, got {reported}",
                case = row.case,
            );
            assert_eq!(
                definition["containerDefinitions"][0]["mountPoints"][0]["readOnly"].as_bool(),
                Some(row.read_only),
                "case {case:?}: expected {operation} to echo the mount point's readOnly, got \
                 {definition}",
                case = row.case,
            );
        }
    }
}
