// SPDX-License-Identifier: CC0-1.0

//! An Amazon EFS file system mounted into Fargate tasks, on the emulator a client STARTS: the
//! built binary, on its own port, with request authentication on, reached over TLS with
//! SigV4-signed calls.
//!
//! RULE under test: **a Fargate task whose revision declares an `efsVolumeConfiguration` volume
//! and whose container mounts it runs that container's program against the NAMED file system's
//! own files, and reports the run: the task reaches `STOPPED` with a stop code that is not a
//! failure to start, `startedAt`/`stoppedAt`, its own `awsvpc` attachment and its container's
//! `exitCode`, and what the program wrote to its standard output is delivered by the `awslogs`
//! driver into the configured group. WHICH files the mount shows is the file system's one
//! namespace, so a container of a LATER task reads byte for byte what an earlier task's
//! container wrote; a mount point whose `readOnly` is `true` still READS it while the kernel
//! refuses every write to it with EROFS (`Read-only file system`), leaving the file as it was;
//! and the file system meters the bytes it then holds.**
//!
//! Member and doc source: `smithy_query(query="shape", shape="MountPoint")` — `readOnly` "if
//! this value is `true`, the container has read-only access to the volume" — `smithy_query(
//! query="shape", shape="EFSVolumeConfiguration")`, whose `rootDirectory` "must either be
//! omitted or set to `/` which will enforce the path set on the EFS access point",
//! `smithy_query(query="shape", shape="Container")` for `exitCode` ("the exit code returned
//! from the container"), and `smithy_query(query="shape", shape="FileSystemSize")` for `Value`
//! ("the latest known metered size (in bytes) of data stored in the file system").
//!
//! Why this suite exists beside the in-process ones. [`crate::ecs_efs_volume_mounts`] and
//! [`crate::ecs_efs_metered_size`] pin this rule over a router assembled INSIDE the test
//! process, with request authentication off and on a runtime the test chose. The emulator a
//! client runs is a different configuration of the same code: every call is verified as a
//! signed request, the cross-service reads a mount makes (Amazon EFS's files, the access
//! point's path and identity, CloudWatch Logs' delivery) are made with the credentials THAT
//! process vends, and every transition the clock owes is materialised on the binary's own
//! multi-thread runtime. This suite is the one that pins the chain THERE, so a mounted volume
//! that works in-process and not on the started emulator is a failure a test reports rather
//! than one only a client polling `DescribeTasks` and `GetLogEvents` sees.
//!
//! Nothing here sleeps for a span: every wait polls its CONDITION until a generous deadline.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::Started;
use crate::query_wire::element;

/// The Region the started emulator signs and serves its calls for, and the zone of the subnet
/// the task and the mount target are placed in.
const REGION: &str = "us-east-1";
const ZONE: &str = "us-east-1a";

/// Amazon EC2's and IAM's form-wire API versions, and the `awsJson1_1` target prefixes of the
/// two RPC services this scenario spans.
const EC2_API_VERSION: &str = "2016-11-15";
const IAM_API_VERSION: &str = "2010-05-08";
const ECS_TARGET_PREFIX: &str = "AmazonEC2ContainerServiceV20141113";
const LOGS_TARGET_PREFIX: &str = "Logs_20140328";

/// The cluster every task below runs in, the one container of every revision, and where the
/// file system is mounted inside it.
const CLUSTER: &str = "startedefsmounts";
const CONTAINER: &str = "app";
const MOUNT_PATH: &str = "/mnt/shared";

/// The image the containers start from. Nothing is fetched from it: what runs is the `command`
/// the launch's own container override states.
const IMAGE: &str = "public.ecr.aws/docker/library/busybox:latest";

/// The log group the containers deliver their output to, and the `awslogs-stream-prefix` their
/// log configuration names — the first segment of the stream each container delivers to.
const LOG_GROUP: &str = "/emulator/ecs/started-efs-mounts";
const STREAM_PREFIX: &str = "efs";

/// The text the kernel's EROFS is reported with, which a write through a read-only mount is
/// refused with. Spelled out here rather than imported from the implementation, so a wrong
/// wording there cannot make this suite pass.
const READ_ONLY_FILE_SYSTEM: &str = "Read-only file system";

/// The bytes the marker line and the appended line hold, as the programs write them.
const APPENDED_LINE: &str = "B-APPEND";

/// How long a poll keeps looking before it calls a state the emulator owes unreached, and how
/// long it leaves between looks. Generous on purpose: the wait ends on the CONDITION, and the
/// deadline is only there so a state that is never reached fails this suite instead of hanging
/// it.
const DEADLINE: Duration = Duration::from_secs(90);
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(200);

/// One Amazon ECS call that must answer 200.
fn ecs(emulator: &Started, case: &str, operation: &str, body: &Value) -> Value {
    let (status, text) = emulator.rpc(
        "ecs",
        &format!("{ECS_TARGET_PREFIX}.{operation}"),
        "application/x-amz-json-1.1",
        body,
    );
    assert_eq!(
        status, 200,
        "case {case:?}: ecs {operation} must answer 200, got {status} with {text}; the log:\n{}",
        emulator.log()
    );
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

/// One CloudWatch Logs call that must answer 200.
fn logs(emulator: &Started, case: &str, operation: &str, body: &Value) -> Value {
    let (status, text) = emulator.rpc(
        "logs",
        &format!("{LOGS_TARGET_PREFIX}.{operation}"),
        "application/x-amz-json-1.1",
        body,
    );
    assert_eq!(
        status, 200,
        "case {case:?}: logs {operation} must answer 200, got {status} with {text}"
    );
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

/// One Amazon EFS call — restJson1, so a METHOD and a PATH rather than a target header —
/// answered with its HTTP status and parsed body.
fn efs(emulator: &Started, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
    let payload = body.map(|json| json.to_string()).unwrap_or_default();
    let (status, text) = emulator.call(
        "elasticfilesystem",
        method,
        path,
        &[("content-type", "application/json")],
        payload.into_bytes(),
    );
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

/// One Amazon EC2 form-wire call that must answer 200, answered with its XML body.
fn ec2(emulator: &Started, case: &str, action: &str, params: &[(&str, &str)]) -> String {
    let (status, body) = emulator.form_call("ec2", EC2_API_VERSION, action, params);
    assert_eq!(
        status, 200,
        "case {case:?}: ec2 {action} must answer 200, got {status} with {body}"
    );
    body
}

/// One IAM form-wire call that must answer 200, answered with its XML body.
fn iam(emulator: &Started, case: &str, action: &str, params: &[(&str, &str)]) -> String {
    let (status, body) = emulator.form_call("iam", IAM_API_VERSION, action, params);
    assert_eq!(
        status, 200,
        "case {case:?}: iam {action} must answer 200, got {status} with {body}"
    );
    body
}

/// A VPC with one PUBLIC subnet and a security group in it, built through Amazon EC2's own API:
/// the internet gateway and the default route to it are the path a task given a public address
/// fetches a public registry's image over, and the subnet is where both the task's interface
/// and the file system's mount target are placed.
fn public_subnet_and_group(emulator: &Started, case: &str) -> (String, String) {
    let vpc = element(
        &ec2(emulator, case, "CreateVpc", &[("CidrBlock", "10.61.0.0/16")]),
        "vpcId",
    );
    let subnet = element(
        &ec2(
            emulator,
            case,
            "CreateSubnet",
            &[
                ("VpcId", &vpc),
                ("CidrBlock", "10.61.1.0/24"),
                ("AvailabilityZone", ZONE),
            ],
        ),
        "subnetId",
    );
    let gateway = element(
        &ec2(emulator, case, "CreateInternetGateway", &[]),
        "internetGatewayId",
    );
    ec2(
        emulator,
        case,
        "AttachInternetGateway",
        &[("InternetGatewayId", &gateway), ("VpcId", &vpc)],
    );
    let table = element(
        &ec2(
            emulator,
            case,
            "DescribeRouteTables",
            &[("Filter.1.Name", "vpc-id"), ("Filter.1.Value.1", &vpc)],
        ),
        "routeTableId",
    );
    ec2(
        emulator,
        case,
        "CreateRoute",
        &[
            ("RouteTableId", &table),
            ("DestinationCidrBlock", "0.0.0.0/0"),
            ("GatewayId", &gateway),
        ],
    );
    let group = element(
        &ec2(
            emulator,
            case,
            "CreateSecurityGroup",
            &[
                ("VpcId", &vpc),
                ("GroupName", "started-efs-mount-tasks"),
                ("GroupDescription", "the tasks and the mount target"),
            ],
        ),
        "groupId",
    );
    (subnet, group)
}

/// One role this service's own principal may assume, allowed `actions` on everything it
/// reaches, created through IAM's own API. Answers its ARN.
///
/// The scenario hands the task two of them: the EXECUTION role Amazon ECS acts as — "Fargate
/// requires task definition to have execution role ARN to support log driver awslogs" — and the
/// TASK role the container's own calls would be signed with, which is the role an EFS mount
/// through an IAM-authorized access point is made as.
fn role(emulator: &Started, case: &str, name: &str, actions: &[&str]) -> String {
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
        emulator,
        case,
        "CreateRole",
        &[("RoleName", name), ("AssumeRolePolicyDocument", &trust)],
    );
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [{ "Effect": "Allow", "Action": actions, "Resource": "*" }],
    })
    .to_string();
    iam(
        emulator,
        case,
        "PutRolePolicy",
        &[
            ("RoleName", name),
            ("PolicyName", "the-calls-this-role-makes"),
            ("PolicyDocument", &document),
        ],
    );
    element(&created, "Arn")
}

/// Look again at `read` until `holds` answers true, and answer the body that satisfied it.
///
/// The CONDITION is what is waited on — a state the clock owes is reached when it is reached,
/// never at a time this suite measures — and the deadline only turns a state that is never
/// reached into a failure.
fn polled(
    case: &str,
    what: &str,
    mut read: impl FnMut() -> Value,
    holds: impl Fn(&Value) -> bool,
) -> Value {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let body = read();
        if holds(&body) {
            return body;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {what} was never reached, last read {body}"
        );
        std::thread::sleep(LOOK_AGAIN_AFTER);
    }
}

/// The lifecycle state one Amazon EFS read reports for the first record of `member`.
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

/// The `networkInterfaceId` an `awsvpc` task's own attachment carries — "for elastic network
/// interfaces, this includes the network interface ID".
fn attached_interface(task: &Value) -> Option<String> {
    task["attachments"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .flat_map(|attachment| {
            attachment["details"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .find_map(|detail| {
            (detail["name"].as_str() == Some("networkInterfaceId"))
                .then(|| detail["value"].as_str().unwrap_or_default().to_string())
        })
}

/// RULE, over the whole scenario a client drives against a STARTED emulator: an
/// `efsVolumeConfiguration` volume mounted into a Fargate task is the named file system's own
/// namespace, the container's run is reported, its output is delivered, a `readOnly` mount
/// refuses every write with the kernel's EROFS while still serving reads, and the file system
/// meters the bytes it holds.
///
/// The rows differ along what the rule generalises over: whether the mount point is read-only,
/// and what the program does through it (create a file and report its own size and mode, read
/// the earlier task's bytes back and append to them, read through a read-only mount and have
/// its append refused, read the whole file afterwards). Each arm runs only once the arm before
/// it has STOPPED, which is what makes the hand-over a hand-over rather than two containers
/// writing at once.
#[test]
fn a_started_emulator_runs_the_shared_file_system_scenario() {
    let emulator = Started::start();
    let case = "the shared file system scenario on a started emulator";

    let (subnet, group) = public_subnet_and_group(&emulator, case);
    let execution_role = role(
        &emulator,
        case,
        "startedefsexec",
        &["logs:CreateLogStream", "logs:PutLogEvents"],
    );
    let task_role_arn = role(
        &emulator,
        case,
        "startedefstask",
        &[
            "elasticfilesystem:ClientMount",
            "elasticfilesystem:ClientWrite",
        ],
    );

    // The file system, with the members this scenario creates it with, polled to `available`.
    let (created_status, created) = efs(
        &emulator,
        "POST",
        "/2015-02-01/file-systems",
        Some(json!({
            "CreationToken": "started-efs-mounts",
            "Encrypted": true,
            "PerformanceMode": "generalPurpose",
            "ThroughputMode": "bursting",
        })),
    );
    assert_eq!(
        created_status, 201,
        "case {case:?}: CreateFileSystem must answer 201, got {created_status} with {created}"
    );
    let file_system = created["FileSystemId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no FileSystemId in {created}"))
        .to_string();
    polled(
        case,
        "the file system reaching available",
        || {
            efs(
                &emulator,
                "GET",
                &format!("/2015-02-01/file-systems?FileSystemId={file_system}"),
                None,
            )
            .1
        },
        |body| life_cycle_state(body, "FileSystems").as_deref() == Some("available"),
    );

    // The mount target the task's networking reaches the file system through, in the subnet the
    // placement names and with the task's own security group, polled to `available`.
    let (mount_status, mount_target) = efs(
        &emulator,
        "POST",
        "/2015-02-01/mount-targets",
        Some(json!({
            "FileSystemId": file_system,
            "SubnetId": subnet,
            "SecurityGroups": [group],
        })),
    );
    assert_eq!(
        mount_status, 200,
        "case {case:?}: CreateMountTarget must answer 200, got {mount_status} with {mount_target}"
    );
    polled(
        case,
        "the mount target reaching available",
        || {
            efs(
                &emulator,
                "GET",
                &format!("/2015-02-01/mount-targets?FileSystemId={file_system}"),
                None,
            )
            .1
        },
        |body| life_cycle_state(body, "MountTargets").as_deref() == Some("available"),
    );

    // The access point the mount is made through: it enforces its own path and applies its own
    // identity to the files, so the container writes as a non-root user under `/data`.
    let (point_status, point) = efs(
        &emulator,
        "POST",
        "/2015-02-01/access-points",
        Some(json!({
            "FileSystemId": file_system,
            "ClientToken": "started-efs-mounts-access-point",
            "PosixUser": { "Uid": 1000, "Gid": 1000 },
            "RootDirectory": {
                "Path": "/data",
                "CreationInfo": { "OwnerUid": 1000, "OwnerGid": 1000, "Permissions": "0755" },
            },
        })),
    );
    assert_eq!(
        point_status, 200,
        "case {case:?}: CreateAccessPoint must answer 200, got {point_status} with {point}"
    );
    let access_point = point["AccessPointId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no AccessPointId in {point}"))
        .to_string();
    polled(
        case,
        "the access point reaching available",
        || {
            efs(
                &emulator,
                "GET",
                &format!("/2015-02-01/access-points?AccessPointId={access_point}"),
                None,
            )
            .1
        },
        |body| life_cycle_state(body, "AccessPoints").as_deref() == Some("available"),
    );

    ecs(
        &emulator,
        case,
        "CreateCluster",
        &json!({ "clusterName": CLUSTER }),
    );
    logs(
        &emulator,
        case,
        "CreateLogGroup",
        &json!({ "logGroupName": LOG_GROUP }),
    );

    // The two revisions, identical but for `mountPoints[0].readOnly`, declaring NO command: the
    // program each container runs arrives with the launch, as a container override.
    for (family, read_only) in [("startedwriter", false), ("startedreadonly", true)] {
        ecs(
            &emulator,
            case,
            "RegisterTaskDefinition",
            &json!({
                "family": family,
                "networkMode": "awsvpc",
                "cpu": "256",
                "memory": "512",
                "executionRoleArn": execution_role,
                "taskRoleArn": task_role_arn,
                "requiresCompatibilities": ["FARGATE"],
                "volumes": [{
                    "name": "shared",
                    "efsVolumeConfiguration": {
                        "fileSystemId": file_system,
                        "transitEncryption": "ENABLED",
                        "authorizationConfig": {
                            "accessPointId": access_point,
                            "iam": "ENABLED",
                        },
                    },
                }],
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
            }),
        );
    }

    let marker = "started-scenario-marker-0123456789";

    // (the arm, the revision it runs, the program the launch overrides its container's command
    // with)
    let arms = [
        (
            "a write through a read-write mount",
            "startedwriter",
            format!(
                "set -e; echo \"$MARKER\" > {MOUNT_PATH}/payload; sync; \
                 echo \"A-SIZE=$(wc -c < {MOUNT_PATH}/payload)\"; \
                 echo \"A-MODE=$(ls -l {MOUNT_PATH}/payload | cut -c1-10)\"; echo A-DONE"
            ),
        ),
        (
            "a later task reading the same file system",
            "startedwriter",
            format!(
                "echo \"B-SAW=$(cat {MOUNT_PATH}/payload)\"; \
                 echo {APPENDED_LINE} >> {MOUNT_PATH}/payload; echo B-DONE"
            ),
        ),
        (
            "a write refused by a read-only mount",
            "startedreadonly",
            format!(
                "echo \"C-READ=$(tr \"\\n\" \"|\" < {MOUNT_PATH}/payload)\"; \
                 if echo C-APPEND 2>/tmp/err >> {MOUNT_PATH}/payload; then echo C-WROTE; \
                 else echo \"C-DENIED-ERR=$(tr \"\\n\" \" \" < /tmp/err)\"; fi; echo C-DONE"
            ),
        ),
        (
            "the content the refused write left behind",
            "startedwriter",
            format!(
                "echo \"D-CONTENT=$(tr \"\\n\" \"|\" < {MOUNT_PATH}/payload)\"; echo D-DONE"
            ),
        ),
    ];

    let mut delivered: Vec<Vec<String>> = Vec::new();
    let mut task_arns: Vec<String> = Vec::new();
    let mut interfaces: Vec<String> = Vec::new();
    for (arm, family, program) in &arms {
        let launched = ecs(
            &emulator,
            arm,
            "RunTask",
            &json!({
                "cluster": CLUSTER,
                "taskDefinition": family,
                "launchType": "FARGATE",
                "count": 1,
                "networkConfiguration": {
                    "awsvpcConfiguration": {
                        "subnets": [subnet],
                        "securityGroups": [group],
                        "assignPublicIp": "ENABLED",
                    },
                },
                "overrides": {
                    "containerOverrides": [{
                        "name": CONTAINER,
                        "command": ["sh", "-c", program],
                        "environment": [{ "name": "MARKER", "value": marker }],
                    }],
                },
            }),
        );
        let task_arn = launched["tasks"][0]["taskArn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {arm:?}: expected RunTask to place a task, {launched}"))
            .to_string();

        // The terminal, fully attributed state a client polls for.
        let task = polled(
            arm,
            "the task reaching STOPPED",
            || {
                ecs(
                    &emulator,
                    arm,
                    "DescribeTasks",
                    &json!({ "cluster": CLUSTER, "tasks": [task_arn] }),
                )["tasks"][0]
                    .clone()
            },
            |task| task["lastStatus"].as_str() == Some("STOPPED"),
        );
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

        // What the container WROTE, out of the stream its `awslogs` driver delivered to.
        let events = logs(
            &emulator,
            arm,
            "GetLogEvents",
            &json!({
                "logGroupName": LOG_GROUP,
                "logStreamName": stream_of(&task_arn),
                "startFromHead": true,
            }),
        );
        let lines: Vec<String> = events["events"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|event| event["message"].as_str().map(str::to_string))
            .collect();
        delivered.push(lines);
        task_arns.push(task_arn);
        interfaces.push(interface);
    }

    // Each task is its OWN task and its own interface: "task B ... with its own distinct awsvpc
    // ENI and task ARN".
    for (first, second) in [(0, 1), (1, 2), (2, 3)] {
        assert_ne!(
            task_arns[first], task_arns[second],
            "expected every placement to be its own task, got {task_arns:?}"
        );
        assert_ne!(
            interfaces[first], interfaces[second],
            "expected every awsvpc task to hold its own interface, got {interfaces:?}"
        );
    }

    // The WRITER: the file it created holds the marker and the newline `echo` ended it with, and
    // a long listing reports a regular writable file.
    let writer = &delivered[0];
    let expected_size = (marker.len() + 1).to_string();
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
    let reader = &delivered[1];
    assert_eq!(
        reported(reader, "B-SAW").as_deref(),
        Some(marker),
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
    let refused = &delivered[2];
    assert_eq!(
        reported(refused, "C-READ").as_deref(),
        Some(format!("{marker}|{APPENDED_LINE}|").as_str()),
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
    assert!(
        refused.iter().any(|line| line == "C-DONE"),
        "case {:?}: expected the read-only program to run to its end, got {refused:?}",
        arms[2].0
    );

    // The CONFIRMATION: the volume holds what the writer and the reader left, and nothing of the
    // refused write.
    let checked = &delivered[3];
    assert_eq!(
        reported(checked, "D-CONTENT").as_deref(),
        Some(format!("{marker}|{APPENDED_LINE}|").as_str()),
        "case {:?}: expected the volume to hold the writer's and the reader's lines and nothing \
         of the refused write, got {checked:?}",
        arms[3].0
    );
    assert!(
        checked.iter().any(|line| line == "D-DONE"),
        "case {:?}: expected the confirming program to run to its end, got {checked:?}",
        arms[3].0
    );

    // The file system METERS what it now holds — the marker line and the appended line, and
    // nothing the read-only mount refused.
    let stored = i64::try_from(marker.len() + 1 + APPENDED_LINE.len() + 1)
        .expect("a file of a few dozen bytes");
    let metered = polled(
        case,
        "the file system metering the bytes it holds",
        || {
            efs(
                &emulator,
                "GET",
                &format!("/2015-02-01/file-systems?FileSystemId={file_system}"),
                None,
            )
            .1
        },
        |body| body["FileSystems"][0]["SizeInBytes"]["Value"].as_i64() == Some(stored),
    );
    let size = metered["FileSystems"][0]["SizeInBytes"].clone();
    assert!(
        size["Timestamp"].is_number(),
        "case {case:?}: expected the metered size to carry when it was determined, got {size}"
    );

    // And the file system's access points are exactly the one that was created.
    let (points_status, points) = efs(
        &emulator,
        "GET",
        &format!("/2015-02-01/access-points?FileSystemId={file_system}"),
        None,
    );
    assert_eq!(
        points_status, 200,
        "case {case:?}: DescribeAccessPoints must answer 200, got {points_status} with {points}"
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
}
