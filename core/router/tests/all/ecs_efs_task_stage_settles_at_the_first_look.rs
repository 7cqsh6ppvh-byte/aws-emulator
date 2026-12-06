// SPDX-License-Identifier: CC0-1.0

//! What a client that polls an EFS-backed Fargate placement sees at EACH look: the stage is
//! settled and fully attributed at the FIRST read that reports it, and every later read of a
//! settled stage answers exactly the same.
//!
//! RULE under test, in two halves that together are what makes a poll loop terminate:
//!
//! * **Nothing a settled stage reports arrives later than the status that reports it.** A task
//!   whose essential container has exited reports `STOPPED` only once that container's run is
//!   over, so the first read that reports `STOPPED` already carries `stopCode`, `startedAt`,
//!   `stoppedAt`, the container's own `lastStatus` and `exitCode` ("the exit code returned from
//!   the container") and the `awsvpc` placement's `attachments[].details[networkInterfaceId]` —
//!   and the container's `awslogs` driver, which "sends container logs to Amazon CloudWatch
//!   Logs" as the container writes them, has already delivered every line that run wrote to
//!   `<awslogs-stream-prefix>/<container name>/<task id>`, both of the streams the program
//!   wrote on. One look per stage is therefore enough: a client never has to look again for a
//!   member or a line the status it already read implies.
//! * **A read changes nothing a later caller sees.** `DescribeTasks`, `GetLogEvents` and
//!   `DescribeFileSystems` are reporting calls, so repeating them re-runs no container,
//!   re-delivers no line and re-meters nothing: the task record a client acted on, the events
//!   its stream holds and the metered `SizeInBytes` of the file system the run wrote through
//!   are the same at the second and the third look as at the first.
//!
//! Member and doc source: `smithy_query(query="shape", shape="Container")` for `exitCode`
//! ("the exit code returned from the container"), `smithy_query(query="shape", shape="Task")`
//! for `stopCode`, `startedAt`, `stoppedAt` and `attachments`,
//! `smithy_query(query="shape", shape="MountPoint")` for `readOnly` ("if this value is `true`,
//! the container has read-only access to the volume"), and
//! `smithy_query(query="shape", shape="FileSystemSize")` for `Value` ("the latest known metered
//! size (in bytes) of data stored in the file system").
//!
//! What this suite drives that the other shared-EFS suites do not: they read each stage ONCE
//! and assert what it says. This one asserts WHEN each answer is available and that it does not
//! move — the two properties a client's poll loop depends on, which a chain that settles only
//! on the second look, or that re-runs a container because somebody described it, would break
//! while still satisfying every suite beside it.
//!
//! The rows differ along what the run produces: how many lines it writes, which of the two
//! streams it writes them on, the status it exits with, and whether its mount point is
//! `readOnly` — a refused write being the one row whose account of itself comes out on
//! standard error.
//!
//! Nothing here sleeps for a span: the one wait polls its CONDITION until a generous deadline,
//! which is there only so a state that is never reached fails this suite instead of hanging it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call below is signed for, and the zone the subnet and the mount target
/// live in.
const REGION: &str = "us-west-2";

/// The cluster the rows run in, the one container of the revisions, and where the file system
/// is mounted inside it.
const CLUSTER: &str = "efsonelook";
const CONTAINER: &str = "app";
const MOUNT_PATH: &str = "/mnt/shared";

/// The image the containers start from. Nothing is fetched from the reference: what runs is the
/// program each launch's own container override states.
const IMAGE: &str = "public.ecr.aws/nginx/nginx:latest";

/// The log group the containers deliver to, and the `awslogs-stream-prefix` their log
/// configuration names — the first segment of the stream each container delivers to.
const LOG_GROUP: &str = "/emulator/ecs/efs-one-look";
const STREAM_PREFIX: &str = "efs";

/// The bytes the first row writes through its read-write mount, which the read-only row reads
/// back.
const MARKER: &str = "one-look-marker-0123456789";

/// The text the kernel's EROFS is reported with. Spelled out here rather than imported from the
/// implementation, so a wrong wording there cannot make this suite pass.
const READ_ONLY_FILE_SYSTEM: &str = "Read-only file system";

/// How many times each settled stage is read AGAIN, to pin that reading it changes nothing.
/// More than one, so a stage that moves on every read and one that moves only once are both
/// caught.
const LATER_LOOKS: usize = 3;

/// How long a poll keeps looking before it calls a state the emulator owes unreached, and how
/// long it leaves between looks. Generous on purpose: the wait ends on the CONDITION, and the
/// deadline is only there so a state that is never reached fails this suite instead of hanging
/// it.
const DEADLINE: Duration = Duration::from_secs(120);
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(100);

/// The services the chain spans, every one of them on ONE shared engine.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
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
    (router, engine)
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

/// One CloudWatch Logs call that must answer 200.
async fn logs(router: &MultiServiceRouter, case: &str, operation: &str, body: Value) -> Value {
    let (status, answer) = rpc(router, "logs", "Logs_20140328", operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: logs {operation} must answer 200, got {status} with {answer}"
    );
    answer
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

/// One form-wire call that must answer 200, answered with its XML body.
async fn form(
    router: &MultiServiceRouter,
    case: &str,
    signing_name: &str,
    host: &str,
    version: &str,
    action: &str,
    parameters: &[(&str, &str)],
) -> String {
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
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: {signing_name} {action} must answer 200, got {status} with {text}"
    );
    text
}

/// One Amazon EC2 call that must answer 200, answered with the text of `element`.
async fn ec2_element(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    parameters: &[(&str, &str)],
    element: &str,
) -> String {
    let text = form(
        router,
        case,
        "ec2",
        &format!("ec2.{REGION}.amazonaws.com"),
        "2016-11-15",
        action,
        parameters,
    )
    .await;
    crate::query_wire::opt_element(&text, element)
        .unwrap_or_else(|| panic!("case {case:?}: no <{element}> in {text}"))
}

/// One IAM call that must answer 200, answered with its XML body.
async fn iam(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    parameters: &[(&str, &str)],
) -> String {
    form(
        router,
        case,
        "iam",
        "iam.amazonaws.com",
        "2010-05-08",
        action,
        parameters,
    )
    .await
}

/// The execution role a Fargate task delivering through `awslogs` is placed under.
async fn execution_role(router: &MultiServiceRouter, case: &str) -> String {
    let name = "efsonelookexec";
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
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": ["logs:CreateLogStream", "logs:PutLogEvents"],
            "Resource": "*",
        }],
    })
    .to_string();
    iam(
        router,
        case,
        "PutRolePolicy",
        &[
            ("RoleName", name),
            ("PolicyName", "deliver-container-logs"),
            ("PolicyDocument", &document),
        ],
    )
    .await;
    crate::query_wire::opt_element(&created, "Arn")
        .unwrap_or_else(|| panic!("case {case:?}: no <Arn> in {created}"))
}

/// The stream the `awslogs` driver delivers one container of one task to:
/// `<prefix>/<container name>/<task id>`, the naming that driver's own documentation states.
fn stream_of(task_arn: &str) -> String {
    let task_id = task_arn.rsplit('/').next().unwrap_or_default();
    format!("{STREAM_PREFIX}/{CONTAINER}/{task_id}")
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

/// What a client ACTS on once a task reports itself stopped — the members this suite asserts
/// are all present at the first such read and unchanged at every later one.
fn settled(task: &Value) -> Value {
    json!({
        "lastStatus": task["lastStatus"],
        "stopCode": task["stopCode"],
        "startedAt": task["startedAt"],
        "stoppedAt": task["stoppedAt"],
        "containerLastStatus": task["containers"][0]["lastStatus"],
        "exitCode": task["containers"][0]["exitCode"],
        "networkInterfaceId": attached_interface(task),
    })
}

/// The messages one `GetLogEvents` read holds, oldest first.
fn messages(read: &Value) -> Vec<String> {
    read["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|event| event["message"].as_str().map(str::to_string))
        .collect()
}

/// The value a delivered line `NAME=<value>` carries, and `None` when no line names it.
fn reported(lines: &[String], name: &str) -> Option<String> {
    lines
        .iter()
        .find_map(|line| line.strip_prefix(&format!("{name}=")))
        .map(str::to_string)
}

/// Look again at one Amazon EFS read until the first record of `member` reports `available`.
///
/// The CONDITION is what is waited on — a state the clock owes is reached when it is reached,
/// never at a time this suite measures — and the deadline only turns a state that is never
/// reached into a failure.
async fn poll_available(
    router: &MultiServiceRouter,
    case: &str,
    what: &str,
    path: &str,
    member: &str,
) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let (_, read) = efs(router, "GET", path, None).await;
        if read[member][0]["LifeCycleState"].as_str() == Some("available") {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {what} never reached available, last read {read}"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// The metered size of one file system, as `DescribeFileSystems` reports it.
async fn metered_size(router: &MultiServiceRouter, case: &str, file_system_id: &str) -> Value {
    let (status, read) = efs(
        router,
        "GET",
        &format!("/2015-02-01/file-systems?FileSystemId={file_system_id}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeFileSystems must answer 200, got {status} with {read}"
    );
    read["FileSystems"][0]["SizeInBytes"]["Value"].clone()
}

/// One row: a run through the mount, what it must deliver and what it must exit with.
struct Row {
    /// What makes this row different from the others.
    case: &'static str,
    /// Whether the revision it runs mounts the volume `readOnly`.
    read_only: bool,
    /// The program the launch overrides the container's command with.
    program: String,
    /// The status its container must report having exited with.
    exit_code: i64,
    /// Lines its stream must already hold at the first read that reports the task stopped.
    delivered: Vec<String>,
    /// Lines its stream must NOT hold.
    withheld: Vec<String>,
}

/// The rows, in the order they run: the writer first, because the rows after it read what it
/// left on the file system.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one line on standard output, exiting 0",
            read_only: false,
            program: format!(
                "set -e; echo \"$MARKER\" > {MOUNT_PATH}/payload; sync; echo ONE-DONE"
            ),
            exit_code: 0,
            delivered: vec!["ONE-DONE".to_string()],
            withheld: Vec::new(),
        },
        Row {
            case: "several lines on both streams, exiting non-zero",
            read_only: false,
            program: format!(
                "echo MANY-1; echo MANY-2; echo MANY-3; \
                 echo \"MANY-SAW=$(cat {MOUNT_PATH}/payload)\"; \
                 echo MANY-DIAGNOSTIC 1>&2; echo MANY-DONE; exit 7"
            ),
            exit_code: 7,
            delivered: vec![
                "MANY-1".to_string(),
                "MANY-2".to_string(),
                "MANY-3".to_string(),
                format!("MANY-SAW={MARKER}"),
                "MANY-DIAGNOSTIC".to_string(),
                "MANY-DONE".to_string(),
            ],
            withheld: Vec::new(),
        },
        Row {
            case: "a write the read-only mount refuses, exiting 0",
            read_only: true,
            program: format!(
                "echo \"RO-SAW=$(cat {MOUNT_PATH}/payload)\"; \
                 echo RO-APPEND >> {MOUNT_PATH}/payload && echo RO-WROTE; echo RO-DONE"
            ),
            exit_code: 0,
            delivered: vec![format!("RO-SAW={MARKER}"), "RO-DONE".to_string()],
            withheld: vec!["RO-WROTE".to_string()],
        },
    ]
}

/// RULE: every stage of an EFS-backed Fargate placement is settled and fully attributed at the
/// first read that reports it — the container's delivered output included — and reading a
/// settled stage again changes nothing.
#[tokio::test]
async fn every_stage_is_settled_at_the_first_look_that_reports_it() {
    let (router, engine) = emulator();
    let case = "the EFS-backed placement";

    // The network the task's interface and the mount target are placed in.
    let vpc = ec2_element(
        &router,
        case,
        "CreateVpc",
        &[("CidrBlock", "10.84.0.0/16")],
        "vpcId",
    )
    .await;
    let subnet = ec2_element(
        &router,
        case,
        "CreateSubnet",
        &[
            ("VpcId", vpc.as_str()),
            ("CidrBlock", "10.84.1.0/24"),
            ("AvailabilityZone", &format!("{REGION}a")),
        ],
        "subnetId",
    )
    .await;
    crate::ec2_network::register_internet_route(&engine, &vpc);
    let role_arn = execution_role(&router, case).await;
    ecs(&router, case, "CreateCluster", json!({ "clusterName": CLUSTER })).await;
    logs(
        &router,
        case,
        "CreateLogGroup",
        json!({ "logGroupName": LOG_GROUP }),
    )
    .await;

    // The file system, its mount target in the task's subnet and the access point the mount is
    // made through, each polled to `available` the way a client does.
    let (status, created) = efs(
        &router,
        "POST",
        "/2015-02-01/file-systems",
        Some(json!({ "CreationToken": "one-look", "Encrypted": true })),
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
    // A mount target can only be created once the file system holding it is `available` — Amazon
    // EFS refuses one into a `creating` file system with `IncorrectFileSystemLifeCycleState` — so
    // a client waits out one stage before it asks for the next.
    poll_available(
        &router,
        case,
        "the file system",
        &format!("/2015-02-01/file-systems?FileSystemId={file_system}"),
        "FileSystems",
    )
    .await;
    let (status, mount_target) = efs(
        &router,
        "POST",
        "/2015-02-01/mount-targets",
        Some(json!({ "FileSystemId": file_system, "SubnetId": subnet })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateMountTarget must answer 200, got {status} with {mount_target}"
    );
    let (status, point) = efs(
        &router,
        "POST",
        "/2015-02-01/access-points",
        Some(json!({
            "FileSystemId": file_system,
            "ClientToken": "one-look-access-point",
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
    for (what, path, member) in [
        (
            "the mount target",
            format!("/2015-02-01/mount-targets?FileSystemId={file_system}"),
            "MountTargets",
        ),
        (
            "the access point",
            format!("/2015-02-01/access-points?AccessPointId={access_point}"),
            "AccessPoints",
        ),
    ] {
        poll_available(&router, case, what, &path, member).await;
    }

    // The two revisions, identical but for `mountPoints[0].readOnly`, neither naming a program:
    // every row below sends its own as the launch's container override.
    for (family, read_only) in [("onelookrw", false), ("onelookro", true)] {
        ecs(
            &router,
            case,
            "RegisterTaskDefinition",
            json!({
                "family": family,
                "networkMode": "awsvpc",
                "cpu": "256",
                "memory": "512",
                "executionRoleArn": role_arn,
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
        )
        .await;
    }

    for row in rows() {
        let case = row.case;
        let family = if row.read_only {
            "onelookro"
        } else {
            "onelookrw"
        };
        let launched = ecs(
            &router,
            case,
            "RunTask",
            json!({
                "cluster": CLUSTER,
                "taskDefinition": family,
                "count": 1,
                "launchType": "FARGATE",
                "networkConfiguration": {
                    "awsvpcConfiguration": {
                        "subnets": [subnet.clone()],
                        "assignPublicIp": "ENABLED",
                    },
                },
                "overrides": {
                    "containerOverrides": [{
                        "name": CONTAINER,
                        "command": ["sh", "-c", row.program.clone()],
                        "environment": [{ "name": "MARKER", "value": MARKER }],
                    }],
                },
            }),
        )
        .await;
        let task_arn = launched["tasks"][0]["taskArn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: RunTask must place a task, got {launched}"))
            .to_string();

        // The FIRST read that reports the task stopped — kept exactly as it came back, because
        // everything below is a claim about what that one read already carried.
        let deadline = Instant::now() + DEADLINE;
        let first = loop {
            let task = ecs(
                &router,
                case,
                "DescribeTasks",
                json!({ "cluster": CLUSTER, "tasks": [task_arn.clone()] }),
            )
            .await["tasks"][0]
                .clone();
            if task["lastStatus"].as_str() == Some("STOPPED") {
                break task;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: the task never reached STOPPED, last read {task}"
            );
            tokio::time::sleep(LOOK_AGAIN_AFTER).await;
        };

        assert_eq!(
            first["stopCode"].as_str(),
            Some("EssentialContainerExited"),
            "case {case:?}: expected the stop of a task whose essential container ended, got \
             {first}"
        );
        assert!(
            first["startedAt"].is_number() && first["stoppedAt"].is_number(),
            "case {case:?}: expected the first read that reports STOPPED to say when the task \
             started and stopped, got {first}"
        );
        assert_eq!(
            (
                first["containers"][0]["lastStatus"].as_str(),
                first["containers"][0]["exitCode"].as_i64(),
            ),
            (Some("STOPPED"), Some(row.exit_code)),
            "case {case:?}: expected the container to report STOPPED with exit code {}, got \
             {first}",
            row.exit_code
        );
        let interface = attached_interface(&first).unwrap_or_else(|| {
            panic!("case {case:?}: expected the awsvpc attachment to carry its interface, {first}")
        });
        assert!(
            interface.starts_with("eni-"),
            "case {case:?}: expected an interface of the account's own, got {interface:?}"
        );

        // ...and the lines that run wrote are ALREADY on its stream, with no second look: the
        // driver delivered them as the container wrote them, before the exit that stopped the
        // task.
        let read = logs(
            &router,
            case,
            "GetLogEvents",
            json!({
                "logGroupName": LOG_GROUP,
                "logStreamName": stream_of(&task_arn),
                "startFromHead": true,
            }),
        )
        .await;
        let lines = messages(&read);
        for line in &row.delivered {
            assert!(
                lines.contains(line),
                "case {case:?}: expected {line:?} to be delivered by the time the task reported \
                 STOPPED, got {lines:?}"
            );
        }
        for line in &row.withheld {
            assert!(
                !lines.contains(line),
                "case {case:?}: {line:?} must not be delivered, got {lines:?}"
            );
        }
        if row.read_only {
            assert!(
                lines.iter().any(|line| line.contains(READ_ONLY_FILE_SYSTEM)),
                "case {case:?}: expected the refused write to be reported with \
                 {READ_ONLY_FILE_SYSTEM:?}, got {lines:?}"
            );
            assert_eq!(
                reported(&lines, "RO-SAW").as_deref(),
                Some(MARKER),
                "case {case:?}: expected the read through the read-only mount to answer the \
                 writer's bytes, got {lines:?}"
            );
        }

        // Reading the settled stage again changes nothing: the same record, the same events,
        // no container run again and no line delivered twice.
        for look in 1..=LATER_LOOKS {
            let later = ecs(
                &router,
                case,
                "DescribeTasks",
                json!({ "cluster": CLUSTER, "tasks": [task_arn.clone()] }),
            )
            .await["tasks"][0]
                .clone();
            assert_eq!(
                settled(&later),
                settled(&first),
                "case {case:?}: look {look} of the stopped task must report what the first read \
                 did, got {later}"
            );
            let again = messages(
                &logs(
                    &router,
                    case,
                    "GetLogEvents",
                    json!({
                        "logGroupName": LOG_GROUP,
                        "logStreamName": stream_of(&task_arn),
                        "startFromHead": true,
                    }),
                )
                .await,
            );
            assert_eq!(
                again, lines,
                "case {case:?}: look {look} at the stream must hold exactly what the first read \
                 held, got {again:?}"
            );
        }
    }

    // The file system METERS what the rows wrote through it, and keeps answering the same: a
    // read of the size is not an occasion to re-meter it.
    let metered = metered_size(&router, case, &file_system).await;
    assert!(
        metered.as_u64().is_some_and(|bytes| bytes > 0),
        "case {case:?}: expected the file system to meter the bytes the runs wrote, got {metered}"
    );
    for look in 1..=LATER_LOOKS {
        ecs(
            &router,
            case,
            "ListTasks",
            json!({ "cluster": CLUSTER, "desiredStatus": "STOPPED" }),
        )
        .await;
        let again = metered_size(&router, case, &file_system).await;
        assert_eq!(
            again, metered,
            "case {case:?}: look {look} at the metered size must answer what the first read \
             answered, got {again}"
        );
    }
}
