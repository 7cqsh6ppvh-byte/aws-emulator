// SPDX-License-Identifier: CC0-1.0

//! Mounting an S3 Files file system FROM INSIDE an instance's guest, on the whole assembled
//! emulator a client talks to.
//!
//! RULE under test: once the control plane reports a mount target of a file system
//! `available`, that file system is SERVED to a client standing inside the mount target's own
//! VPC — the client mounts it by any name that endpoint answers to (the file system's own id,
//! the address the mount target reports, or a host name whose first label is that id), a file
//! written through the mount is read back byte for byte through any mount of the SAME file
//! system, the mount is genuinely a network filesystem (`findmnt -no FSTYPE` is the type the
//! kernel holds it as and `stat -f -c %T` the type a statfs of it reports), and every such
//! write is an object of the bucket the file system is a view of. A file system no `available`
//! mount target of the CLIENT's own VPC serves, and an address no such mount target reports,
//! serve nothing: the mount fails the way `mount(8)` fails, and the invocation that attempted
//! it still carries what the script had written before it.
//!
//! This suite drives the ASSEMBLED router — every service mounted on one engine, as
//! `core/router/src/lib.rs` assembles it — because the behaviour is derived across six of
//! those services: the bucket through Amazon S3, the file system and its mount target through
//! S3 Files, the VPCs, subnets, security groups and instances through Amazon EC2, the role the
//! instances run as through IAM, and the script itself through Systems Manager's Run Command,
//! which is what delivers a program to a guest. Nothing reaches into a state struct: every
//! fact is written and read through the service that owns it, and the mount happens inside the
//! guest, as the script's own `mount` command. Assembling the whole router costs stack (see
//! `boot_serve.rs`), so it is built — and the requests driven — on a sized thread.
//!
//! The rows span what the rule generalises over: how the mount NAMES the endpoint (three
//! forms), the size of the payload written through it (one byte, tens of bytes), how deep
//! under the mount point the file lies (the mount root, one directory, two), the media type
//! the file's name states, and — for the negative half — whether the client stands in the
//! mount target's own VPC and whether the address it names is one any mount target reports.
//!
//! Nothing here waits a fixed time: every span this suite crosses — Amazon EC2's move to
//! `running`, the node's registration, the file system's and the mount target's own `creating`
//! spans and the invocation's move off `Pending` — is a stored due instant, so a case LOOKS
//! AGAIN until the condition holds or [`DEADLINE`] passes, and no assertion is made about
//! elapsed time.

use std::sync::Arc;
use std::time::{Duration, Instant};

use aws_emulator_router::{build_router, InMemoryEngine};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode};

/// Keep this at or above `boot_serve.rs`'s stack: the same assembly runs here.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The Region every request below is signed for, and the location constraint the bucket is
/// created with.
const REGION: &str = "eu-west-2";

/// The EC2 API version a client sends in an ec2Query body.
const EC2_API_VERSION: &str = "2016-11-15";

/// The IAM API version a client sends in an awsQuery body.
const IAM_API_VERSION: &str = "2010-05-08";

/// The public Systems Manager parameter a client resolves the Amazon Linux 2023 image id
/// through, which is the image these instances are launched from.
const AL2023_PARAMETER: &str =
    "/aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64";

/// The AWS-managed policy a client attaches to an instance profile's role so the agent in the
/// guest registers the node and takes the commands sent to it.
const SSM_CORE_POLICY: &str = "arn:aws:iam::aws:policy/AmazonSSMManagedInstanceCore";

/// The service principal a role has to admit for Amazon EC2 to act as it on an instance's
/// behalf.
const EC2_PRINCIPAL: &str = "ec2.amazonaws.com";

/// The service principal the role a file system reads and writes its bucket as admits.
const S3FILES_PRINCIPAL: &str = "s3files.amazonaws.com";

/// The document Run Command runs a shell script on a Linux node with.
const SHELL_DOCUMENT: &str = "AWS-RunShellScript";

/// The instance state a client's `instance_running` waiter waits for.
const RUNNING: &str = "running";

/// The `PingStatus` of a node whose agent is responding.
const ONLINE: &str = "Online";

/// The invocation statuses a client polls `GetCommandInvocation` for.
const SUCCESS_STATUS: &str = "Success";
const FAILED_STATUS: &str = "Failed";

/// The statuses an invocation has reached its end in
/// (`smithy_query(query="shape",shape="CommandInvocationStatus")`).
const TERMINAL_STATUSES: &[&str] = &["Success", "Cancelled", "TimedOut", "Failed"];

/// The lifecycle state this service reports for a resource that is usable
/// (`smithy_query(query="shape",shape="LifeCycleState")`).
const AVAILABLE: &str = "available";

/// The directory the scripts below mount the file system at.
const MOUNT_POINT: &str = "/mnt/sim2real-s3files";

/// The filesystem type the documented mount of an S3 File System names — `mount -t s3files
/// <fileSystemId>:/ <dir>`, performed by the mount helper the file-system utilities package
/// ships.
const MOUNT_TYPE: &str = "s3files";

/// The options that documented mount carries: the mount is made over TLS, as the instance's
/// own role.
const MOUNT_OPTIONS: &str = "tls,iam";

/// The package the documented procedure installs the mount helper from
/// (`dnf install -y amazon-efs-utils`).
const FILE_SYSTEM_UTILITIES: &str = "amazon-efs-utils";

/// The filesystem type a listing of the machine's mounts reports for such a mount, and the
/// type a statfs of a path on it reports — the two independent probes a client confirms a
/// network filesystem with.
const MOUNT_FSTYPE: &str = "nfs4";
const STATFS_TYPE: &str = "nfs";

/// The exit code `mount` fails with: "32 mount failure" (`mount(8)`, EXIT STATUS).
const MOUNT_FAILURE: i64 = 32;

/// The device every Amazon Linux guest has for discarding what a program writes, which is
/// where `tee`'s own copy of the payload goes so the script's output holds only its own lines.
const NULL_DEVICE: &str = "/dev/null";

/// How long a case is given for a condition another component's clock owes.
///
/// Generous on purpose: each span is a stored due instant and nothing sleeps for one, so a
/// case looks again until the condition holds. All this bound is for is that a move that never
/// comes fails instead of hanging; nothing asserts on elapsed time.
const DEADLINE: Duration = Duration::from_secs(120);

/// How long one look-again cycle pauses before polling again. Not a bound on anything.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// A SigV4 `Authorization` header whose credential scope names `signing_name`, which is what
/// routes the request and where its Region comes from; the signature is never checked.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host;x-amz-date, Signature=deadbeef"
    )
}

/// One answer, reduced to what a client branches on.
#[derive(Debug)]
struct Answer {
    status: u16,
    /// The body as the service wrote it, which is what an XML wire — and a raw object — is
    /// read from.
    text: String,
    /// The same body parsed, for a JSON wire.
    body: Value,
}

/// One request this suite sends: where it goes, and what it carries.
struct Call<'a> {
    /// The signing name whose endpoint it is sent to, which is what routes it.
    signing_name: &'a str,
    method: &'a str,
    path: &'a str,
    content_type: &'a str,
    /// `x-amz-target`, for the RPC wires that carry the operation in a header.
    target: Option<String>,
    body: String,
}

/// One request at `call.signing_name`'s endpoint in [`REGION`].
fn send(router: &MultiServiceRouter, runtime: &tokio::runtime::Runtime, call: Call<'_>) -> Answer {
    let Call {
        signing_name,
        method,
        path,
        content_type,
        target,
        body,
    } = call;
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host)
        .header("authorization", authorization(signing_name))
        .header("content-type", content_type);
    if let Some(target) = target {
        builder = builder.header("x-amz-target", target);
    }
    let request = builder
        .body(bytes::Bytes::from(body))
        .expect("a well-formed request");
    let response = runtime.block_on(router.dispatch(request));
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    let body = serde_json::from_str(&text).unwrap_or(Value::Null);
    Answer { status, text, body }
}

/// A form body carrying `action`, `version` and the parameters as written.
fn form_body(action: &str, version: &str, parameters: &[(&str, &str)]) -> String {
    let mut body = format!("Action={action}&Version={version}");
    for (name, value) in parameters {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    body
}

/// One form-encoded action at `signing_name`'s endpoint — the ec2Query and awsQuery wires.
fn form_call<'a>(
    signing_name: &'a str,
    version: &str,
    action: &str,
    parameters: &[(&str, &str)],
) -> Call<'a> {
    Call {
        signing_name,
        method: "POST",
        path: "/",
        content_type: "application/x-www-form-urlencoded",
        target: None,
        body: form_body(action, version, parameters),
    }
}

/// One ec2Query action of Amazon EC2 that must be served, as its XML body.
fn ec2_ok(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    action: &str,
    parameters: &[(&str, &str)],
) -> String {
    let answer = send(
        router,
        runtime,
        form_call("ec2", EC2_API_VERSION, action, parameters),
    );
    assert_eq!(
        answer.status, 200,
        "case {case:?}: Amazon EC2 {action} must be served, got {answer:?}"
    );
    answer.text
}

/// One awsQuery action of IAM that must be served, as its XML body.
fn iam_ok(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    action: &str,
    parameters: &[(&str, &str)],
) -> String {
    let answer = send(
        router,
        runtime,
        form_call("iam", IAM_API_VERSION, action, parameters),
    );
    assert_eq!(
        answer.status, 200,
        "case {case:?}: IAM {action} must be served, got {answer:?}"
    );
    answer.text
}

/// One Systems Manager operation over its awsJson1_1 wire that must be served.
fn ssm_ok(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let answer = send(
        router,
        runtime,
        Call {
            signing_name: "ssm",
            method: "POST",
            path: "/",
            content_type: "application/x-amz-json-1.1",
            target: Some(format!("AmazonSSM.{operation}")),
            body: body.to_string(),
        },
    );
    assert_eq!(
        answer.status, 200,
        "case {case:?}: Systems Manager {operation} must be served, got {answer:?}"
    );
    answer.body
}

/// One S3 Files route over its restJson1 wire that must be served, as its parsed body.
fn s3files_ok(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Value {
    let answer = send(
        router,
        runtime,
        Call {
            signing_name: MOUNT_TYPE,
            method,
            path,
            content_type: "application/json",
            target: None,
            body: body.map(|value| value.to_string()).unwrap_or_default(),
        },
    );
    assert!(
        (200..300).contains(&answer.status),
        "case {case:?}: S3 Files {method} {path} must be served, got {answer:?}"
    );
    answer.body
}

/// One S3 request, whose bodies are XML and whose objects are raw bytes.
fn s3(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    method: &str,
    path: &str,
    body: String,
) -> Answer {
    send(
        router,
        runtime,
        Call {
            signing_name: "s3",
            method,
            path,
            content_type: "application/xml",
            target: None,
            body,
        },
    )
}

/// Create `bucket` and turn object versioning on, which is what a file system's bucket has to
/// carry — S3 Files refuses a create over a bucket S3 does not report `Enabled` for.
fn create_bucket(router: &MultiServiceRouter, runtime: &tokio::runtime::Runtime, bucket: &str) {
    let created = s3(
        router,
        runtime,
        "PUT",
        &format!("/{bucket}"),
        format!(
            "<CreateBucketConfiguration xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">\
             <LocationConstraint>{REGION}</LocationConstraint></CreateBucketConfiguration>"
        ),
    );
    assert_eq!(
        created.status, 200,
        "setup: CreateBucket({bucket:?}) must be served, got {created:?}"
    );
    let versioned = s3(
        router,
        runtime,
        "PUT",
        &format!("/{bucket}?versioning"),
        "<VersioningConfiguration xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">\
         <Status>Enabled</Status></VersioningConfiguration>"
            .to_string(),
    );
    assert_eq!(
        versioned.status, 200,
        "setup: PutBucketVersioning({bucket:?}) must be served, got {versioned:?}"
    );
}

/// A trust policy admitting `principal` and nothing else, written with none of `&`, `=`, `+`
/// or `%` in it.
fn trust_policy(principal: &str) -> String {
    format!(
        "{{\"Version\":\"2012-10-17\",\"Statement\":[{{\"Effect\":\"Allow\",\
         \"Principal\":{{\"Service\":\"{principal}\"}},\"Action\":\"sts:AssumeRole\"}}]}}"
    )
}

/// Build the instance profile the instances below run as, the way a client builds one, so the
/// agent in each guest registers its node and takes the commands sent to it.
fn create_profile(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    profile: &str,
    role: &str,
) {
    let trust = trust_policy(EC2_PRINCIPAL);
    iam_ok(
        router,
        runtime,
        profile,
        "CreateRole",
        &[("RoleName", role), ("AssumeRolePolicyDocument", &trust)],
    );
    iam_ok(
        router,
        runtime,
        profile,
        "AttachRolePolicy",
        &[("RoleName", role), ("PolicyArn", SSM_CORE_POLICY)],
    );
    iam_ok(
        router,
        runtime,
        profile,
        "CreateInstanceProfile",
        &[("InstanceProfileName", profile)],
    );
    iam_ok(
        router,
        runtime,
        profile,
        "AddRoleToInstanceProfile",
        &[("InstanceProfileName", profile), ("RoleName", role)],
    );
}

/// The role the file system reads and writes its bucket as, as the ARN IAM minted for it.
fn create_file_system_role(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    role: &str,
) -> String {
    let trust = trust_policy(S3FILES_PRINCIPAL);
    let created = iam_ok(
        router,
        runtime,
        role,
        "CreateRole",
        &[("RoleName", role), ("AssumeRolePolicyDocument", &trust)],
    );
    element(&created, "Arn")
}

/// The image id the public Systems Manager parameter resolves to.
fn image_id(router: &MultiServiceRouter, runtime: &tokio::runtime::Runtime) -> String {
    let answered = ssm_ok(
        router,
        runtime,
        "the image",
        "GetParameter",
        &json!({ "Name": AL2023_PARAMETER }),
    );
    answered["Parameter"]["Value"]
        .as_str()
        .unwrap_or_else(|| panic!("GetParameter must report an image id, got {answered}"))
        .to_string()
}

/// Create a VPC of this suite's own over `block` and one subnet in it, as the repro of a
/// client that provisions a dedicated network for its file system does — answering the VPC and
/// the subnet.
fn dedicated_network(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    block: &str,
    subnet_block: &str,
) -> (String, String) {
    let created = ec2_ok(router, runtime, case, "CreateVpc", &[("CidrBlock", block)]);
    let vpc = element(&created, "vpcId");
    let zone = format!("{REGION}a");
    let created = ec2_ok(
        router,
        runtime,
        case,
        "CreateSubnet",
        &[
            ("VpcId", &vpc),
            ("CidrBlock", subnet_block),
            ("AvailabilityZone", &zone),
        ],
    );
    let subnet = element(&created, "subnetId");
    (vpc, subnet)
}

/// A security group of `vpc` whose only ingress is the port a client mounts a file system over
/// from the group itself, which is the group a mount target is created with.
fn mount_security_group(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    vpc: &str,
    name: &str,
) -> String {
    let created = ec2_ok(
        router,
        runtime,
        case,
        "CreateSecurityGroup",
        &[
            ("GroupName", name),
            ("GroupDescription", "the mount targets of this suite"),
            ("VpcId", vpc),
        ],
    );
    let group = element(&created, "groupId");
    // The port a network filesystem is mounted over, admitted from the group itself — the
    // ingress the documented procedure opens before it creates the mount target.
    ec2_ok(
        router,
        runtime,
        case,
        "AuthorizeSecurityGroupIngress",
        &[
            ("GroupId", group.as_str()),
            ("IpPermissions.1.IpProtocol", "tcp"),
            ("IpPermissions.1.FromPort", "2049"),
            ("IpPermissions.1.ToPort", "2049"),
            ("IpPermissions.1.Groups.1.GroupId", group.as_str()),
        ],
    );
    group
}

/// Create one file system over `bucket_arn` and look again until it reports `available`, which
/// is the state a mount target can be created in — answering its id and the account id the
/// service reports as its owner.
fn available_file_system(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    bucket_arn: &str,
    role_arn: &str,
) -> (String, String) {
    let created = s3files_ok(
        router,
        runtime,
        case,
        "PUT",
        "/file-systems",
        Some(json!({ "bucket": bucket_arn, "roleArn": role_arn })),
    );
    let file_system_id = created["fileSystemId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: CreateFileSystem must mint an id, got {created}"))
        .to_string();
    let owner_id = created["ownerId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: CreateFileSystem must report an owner, got {created}"))
        .to_string();
    let until = Instant::now() + DEADLINE;
    loop {
        let read = s3files_ok(
            router,
            runtime,
            case,
            "GET",
            &format!("/file-systems/{file_system_id}"),
            None,
        );
        if read["status"].as_str() == Some(AVAILABLE) {
            return (file_system_id, owner_id);
        }
        assert!(
            Instant::now() < until,
            "case {case:?}: expected {file_system_id} to reach {AVAILABLE}, last read {read}"
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// Grant the account's root principal every action of this service on the file system, which
/// is the resource policy the documented procedure puts before it mounts.
fn put_file_system_policy(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    file_system_id: &str,
    owner_id: &str,
) {
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "AWS": format!("arn:aws:iam::{owner_id}:root") },
            "Action": format!("{MOUNT_TYPE}:*"),
            "Resource": "*",
        }],
    })
    .to_string();
    s3files_ok(
        router,
        runtime,
        case,
        "PUT",
        &format!("/file-systems/{file_system_id}/policy"),
        Some(json!({ "policy": document })),
    );
}

/// Create one mount target for `file_system_id` in `subnet` with `group` and look again until
/// the control plane reports it `available` — answering the address and the VPC it reports,
/// which is what a client mounts the file system by and where from.
fn available_mount_target(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    file_system_id: &str,
    subnet: &str,
    group: &str,
) -> (String, String) {
    let created = s3files_ok(
        router,
        runtime,
        case,
        "PUT",
        "/mount-targets",
        Some(json!({
            "fileSystemId": file_system_id,
            "subnetId": subnet,
            "securityGroups": [group],
        })),
    );
    let mount_target_id = created["mountTargetId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: CreateMountTarget must mint an id, got {created}")
        })
        .to_string();
    let until = Instant::now() + DEADLINE;
    loop {
        let read = s3files_ok(
            router,
            runtime,
            case,
            "GET",
            &format!("/mount-targets/{mount_target_id}"),
            None,
        );
        if read["status"].as_str() == Some(AVAILABLE) {
            let address = read["ipv4Address"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: an {AVAILABLE} mount target must report an address, got \
                         {read}"
                    )
                })
                .to_string();
            let vpc = read["vpcId"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: a mount target must report its VPC, got {read}")
                })
                .to_string();
            return (address, vpc);
        }
        assert!(
            Instant::now() < until,
            "case {case:?}: expected {mount_target_id} to reach {AVAILABLE}, last read {read}"
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// Launch one instance in `subnet`, running as `profile`, as the instance id Amazon EC2
/// answered with.
fn launch(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    image: &str,
    subnet: &str,
    profile: &str,
) -> String {
    let launched = ec2_ok(
        router,
        runtime,
        case,
        "RunInstances",
        &[
            ("ImageId", image),
            ("MinCount", "1"),
            ("MaxCount", "1"),
            ("SubnetId", subnet),
            ("IamInstanceProfile.Name", profile),
        ],
    );
    element(&launched, "instanceId")
}

/// Look again until Amazon EC2 reports `instance_id` running — the condition a client's
/// `instance_running` waiter waits for — and then until Systems Manager reports it as a
/// managed node whose agent is responding.
fn when_managed(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    instance_id: &str,
) {
    let until = Instant::now() + DEADLINE;
    loop {
        let described = ec2_ok(
            router,
            runtime,
            case,
            "DescribeInstances",
            &[("InstanceId.1", instance_id)],
        );
        if described.contains(&format!("<name>{RUNNING}</name>")) {
            break;
        }
        assert!(
            Instant::now() < until,
            "case {case:?}: expected Amazon EC2 to report {instance_id} {RUNNING}"
        );
        std::thread::sleep(POLL_INTERVAL);
    }
    loop {
        let reported = ssm_ok(
            router,
            runtime,
            case,
            "DescribeInstanceInformation",
            &json!({ "Filters": [{ "Key": "InstanceIds", "Values": [instance_id] }] }),
        );
        let online = reported["InstanceInformationList"]
            .as_array()
            .is_some_and(|listed| {
                listed
                    .iter()
                    .any(|node| node["PingStatus"].as_str() == Some(ONLINE))
            });
        if online {
            break;
        }
        assert!(
            Instant::now() < until,
            "case {case:?}: expected {instance_id} to become a managed node reporting {ONLINE}"
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// Send `commands` to the guest of `instance_id` as one shell script, and look again until the
/// invocation has reached a terminal status — answering the whole `GetCommandInvocation`
/// report, which is what a client reads the script's streams and its exit code out of.
fn ran_in_guest(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    instance_id: &str,
    commands: &[String],
) -> Value {
    let sent = ssm_ok(
        router,
        runtime,
        case,
        "SendCommand",
        &json!({
            "DocumentName": SHELL_DOCUMENT,
            "InstanceIds": [instance_id],
            "Parameters": { "commands": commands },
        }),
    );
    let command_id = sent["Command"]["CommandId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: SendCommand must mint a command id, got {sent}"))
        .to_string();
    let until = Instant::now() + DEADLINE;
    loop {
        let reported = ssm_ok(
            router,
            runtime,
            case,
            "GetCommandInvocation",
            &json!({ "CommandId": command_id, "InstanceId": instance_id }),
        );
        if reported["Status"]
            .as_str()
            .is_some_and(|status| TERMINAL_STATUSES.contains(&status))
        {
            return reported;
        }
        assert!(
            Instant::now() < until,
            "case {case:?}: expected the invocation of {command_id} to reach a terminal status, \
             last read {reported}"
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// What the script wrote on standard output, as `GetCommandInvocation` reports it.
fn written(report: &Value) -> String {
    report["StandardOutputContent"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// The object the bucket holds at `key`, as the bytes a read of it answers — and `None` for a
/// key the bucket serves nothing at.
fn object_at(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    bucket: &str,
    key: &str,
) -> Option<String> {
    let read = s3(
        router,
        runtime,
        "GET",
        &format!("/{bucket}/{key}"),
        String::new(),
    );
    match read.status {
        200 => Some(read.text),
        _ => None,
    }
}

/// The directory of `path`, when it lies under one.
fn directory_of(path: &str) -> Option<&str> {
    path.rsplit_once('/').map(|(directory, _)| directory)
}

/// One row of the mount table: how the mount names the endpoint, where under the mount point
/// the file is written, and the payload written through it.
struct MountRow {
    case: &'static str,
    /// The path of the file, relative to the mount root — which is also the key the object it
    /// becomes is held at, the file system below carrying no prefix.
    path: &'static str,
    payload: &'static str,
}

/// The rows, spanning how a client names the endpoint, the depth of the file, the media type
/// its name states and the size of the payload.
const MOUNT_ROWS: &[MountRow] = &[
    MountRow {
        case: "the file system's own id, at the mount root",
        path: "sim2real-roundtrip.txt",
        payload: "payload-written-through-the-mount-by-its-file-system-id",
    },
    MountRow {
        case: "the address the mount target reports, one directory down",
        path: "notes/second.json",
        payload: "payload-0123456789",
    },
    MountRow {
        case: "a host name whose first label is the file system's id, two directories down",
        path: "a/deeper/third.log",
        payload: "p",
    },
];

/// The script a client installs the mount helper with, mounts `named` by, writes `payload`
/// through, reads back, and probes the two independent filesystem facts with — the documented
/// procedure for mounting an S3 File System, `also_read` naming a file an earlier mount wrote.
fn mount_write_read_script(
    named: &str,
    path: &str,
    payload: &str,
    also_read: Option<&str>,
) -> Vec<String> {
    let mut script = vec![
        "set -e".to_string(),
        format!("sudo dnf install -y {FILE_SYSTEM_UTILITIES}"),
        format!("sudo mkdir -p {MOUNT_POINT}"),
        format!("sudo mount -t {MOUNT_TYPE} -o {MOUNT_OPTIONS} {named}:/ {MOUNT_POINT}"),
    ];
    if let Some(directory) = directory_of(path) {
        script.push(format!("sudo mkdir -p {MOUNT_POINT}/{directory}"));
    }
    script.push(format!(
        "echo -n {payload} | sudo tee {MOUNT_POINT}/{path} > {NULL_DEVICE}"
    ));
    script.push(format!("echo CONTENT:$(cat {MOUNT_POINT}/{path})"));
    if let Some(earlier) = also_read {
        script.push(format!("echo SEEN:$(cat {MOUNT_POINT}/{earlier})"));
    }
    script.push(format!("echo FSTYPE:$(findmnt -no FSTYPE {MOUNT_POINT})"));
    script.push(format!("echo MAGIC:$(stat -f -c %T {MOUNT_POINT})"));
    script.push(format!("sudo umount {MOUNT_POINT}"));
    script
}

/// The script a client attempts a mount of `named` with after writing one line of its own: the
/// line is what a client reads back off an invocation whose script then failed.
fn attempted_mount_script(named: &str, marker: &str) -> Vec<String> {
    vec![
        format!("echo STARTED:{marker}"),
        "set -e".to_string(),
        format!("sudo mkdir -p {MOUNT_POINT}"),
        format!("sudo mount -t {MOUNT_TYPE} -o {MOUNT_OPTIONS} {named}:/ {MOUNT_POINT}"),
        format!("echo FSTYPE:$(findmnt -no FSTYPE {MOUNT_POINT})"),
    ]
}

#[test]
fn an_available_mount_target_serves_the_file_system_it_reports_an_address_for() {
    std::thread::Builder::new()
        .name("s3files-mount-in-a-guest".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(engine);
            // Signatures are not what this suite is about; the router still reads the SigV4
            // credential scope, which is where each call's Region comes from.
            router.set_request_authentication(false);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .expect("a current-thread runtime");

            create_profile(&router, &runtime, "s3files-mount-node", "s3files-node-role");
            let image = image_id(&router, &runtime);
            let (served_vpc, served_subnet) = dedicated_network(
                &router,
                &runtime,
                "the mount target's own network",
                "10.93.0.0/16",
                "10.93.0.0/24",
            );
            let (_other_vpc, other_subnet) = dedicated_network(
                &router,
                &runtime,
                "a network with no mount target of this file system",
                "10.94.0.0/16",
                "10.94.0.0/24",
            );
            let group = mount_security_group(
                &router,
                &runtime,
                "the mount target's group",
                &served_vpc,
                "s3files-mount-target",
            );

            // The bucket the file system is a view of, the role it reads and writes that
            // bucket as, and the file system itself — waited to `available`, with the resource
            // policy the documented procedure puts before it mounts.
            let bucket = "s3files-mount-round-trip";
            create_bucket(&router, &runtime, bucket);
            let bucket_arn = format!("arn:aws:s3:::{bucket}");
            let role_arn = create_file_system_role(&router, &runtime, "s3files-mount-role");
            let (file_system, owner_id) = available_file_system(
                &router,
                &runtime,
                "the file system",
                &bucket_arn,
                &role_arn,
            );
            put_file_system_policy(
                &router,
                &runtime,
                "the file system's policy",
                &file_system,
                &owner_id,
            );

            // The mount target, waited to `available` — which is the signal a client mounts on
            // — and the address and VPC it reports, which is what it has to serve at.
            let (address, mount_target_vpc) = available_mount_target(
                &router,
                &runtime,
                "the mount target",
                &file_system,
                &served_subnet,
                &group,
            );
            assert_eq!(
                mount_target_vpc, served_vpc,
                "the mount target must report the VPC its subnet is in, got \
                 {mount_target_vpc:?}"
            );

            // One instance in the mount target's own subnet, and one in a network that has no
            // mount target of this file system at all.
            let node = launch(
                &router,
                &runtime,
                "the node in the mount target's own subnet",
                &image,
                &served_subnet,
                "s3files-mount-node",
            );
            let node_elsewhere = launch(
                &router,
                &runtime,
                "the node in the other network",
                &image,
                &other_subnet,
                "s3files-mount-node",
            );
            when_managed(
                &router,
                &runtime,
                "the node in the mount target's own subnet",
                &node,
            );
            when_managed(&router, &runtime, "the node in the other network", &node_elsewhere);

            // Three names for ONE endpoint, each mounted from the node in the mount target's
            // own VPC: the file system's own id, the address the mount target reports, and a
            // host name whose first label is that id. Every row writes its own file through
            // its own mount and reads it back; every row after the first also reads the file
            // the FIRST row wrote, because what one mount writes is a file of the file system
            // rather than of the mount.
            let first_path = MOUNT_ROWS[0].path;
            for (index, row) in MOUNT_ROWS.iter().enumerate() {
                let case = row.case;
                let named = match index {
                    0 => file_system.clone(),
                    1 => address.clone(),
                    _ => format!("{file_system}.{MOUNT_TYPE}.{REGION}.amazonaws.com"),
                };
                let also_read = (index > 0).then_some(first_path);
                let report = ran_in_guest(
                    &router,
                    &runtime,
                    case,
                    &node,
                    &mount_write_read_script(&named, row.path, row.payload, also_read),
                );
                assert_eq!(
                    report["Status"].as_str(),
                    Some(SUCCESS_STATUS),
                    "case {case:?}: the mount/write/read script of {named:?} must succeed, got \
                     {report}"
                );
                let output = written(&report);
                let mut expected = vec![
                    format!("CONTENT:{}", row.payload),
                    format!("FSTYPE:{MOUNT_FSTYPE}"),
                    format!("MAGIC:{STATFS_TYPE}"),
                ];
                if also_read.is_some() {
                    expected.push(format!("SEEN:{}", MOUNT_ROWS[0].payload));
                }
                for line in expected {
                    assert!(
                        output.lines().any(|written| written == line),
                        "case {case:?}: the script of {named:?} must write {line:?}, got \
                         {output:?}"
                    );
                }
            }

            // ... and every one of those writes is an object of the bucket the file system is
            // a view of, at the file's own path: the file system carries no prefix, so the key
            // is the path, and the object holds the bytes the script wrote.
            for row in MOUNT_ROWS {
                let case = row.case;
                let read = object_at(&router, &runtime, bucket, row.path);
                assert_eq!(
                    read.as_deref(),
                    Some(row.payload),
                    "case {case:?}: the bucket must hold the mount write at {:?}, got {read:?}",
                    row.path
                );
            }

            // A file system no `available` mount target of the CLIENT's own VPC serves is a
            // mount of nothing: the script's own mount fails the way `mount` fails, the
            // invocation reports that exit code, and what the script wrote BEFORE the mount is
            // still what a client reads back off it.
            let marker = "from-the-other-network";
            let report = ran_in_guest(
                &router,
                &runtime,
                "a node in a network with no mount target of the file system",
                &node_elsewhere,
                &attempted_mount_script(&file_system, marker),
            );
            assert_eq!(
                (report["Status"].as_str(), report["ResponseCode"].as_i64()),
                (Some(FAILED_STATUS), Some(MOUNT_FAILURE)),
                "a mount from a network no mount target of the file system is in must fail the \
                 way mount fails, got {report}"
            );
            let output = written(&report);
            assert!(
                output.lines().any(|line| line == format!("STARTED:{marker}")),
                "a failed invocation must still carry what its script wrote, got {output:?}"
            );
            assert!(
                !output.contains("FSTYPE:"),
                "nothing must be probed after a mount that did not happen, got {output:?}"
            );

            // ... and so is an address inside the served VPC that no mount target reports:
            // what serves is the address an `available` mount target answered with, not the
            // network it lies in.
            let unserved = "10.93.0.254";
            assert_ne!(
                unserved, address,
                "the unserved address must not be the one the mount target reports"
            );
            let marker = "at-an-address-nothing-answers-at";
            let report = ran_in_guest(
                &router,
                &runtime,
                "an address no mount target reports",
                &node,
                &attempted_mount_script(unserved, marker),
            );
            assert_eq!(
                (report["Status"].as_str(), report["ResponseCode"].as_i64()),
                (Some(FAILED_STATUS), Some(MOUNT_FAILURE)),
                "a mount of an address no mount target reports must fail the way mount fails, \
                 got {report}"
            );
            let output = written(&report);
            assert!(
                output.lines().any(|line| line == format!("STARTED:{marker}")),
                "a failed invocation must still carry what its script wrote, got {output:?}"
            );
            assert!(
                !output.contains("FSTYPE:"),
                "nothing must be probed after a mount that did not happen, got {output:?}"
            );
        })
        .expect("a sized thread")
        .join()
        .expect("the suite thread");
}
