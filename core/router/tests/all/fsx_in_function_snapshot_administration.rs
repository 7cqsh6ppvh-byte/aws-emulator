// SPDX-License-Identifier: CC0-1.0

//! What a RUNNING function can do to Amazon FSx with the AWS SDK its managed runtime
//! supplies, and what decides each of those calls.
//!
//! > **RULE: a managed runtime ships the AWS SDK with the catalog of every service this
//! > emulator binds requests for, so `boto3.client("<token>")` inside a handler CONSTRUCTS a
//! > client for any of them and the call it makes is a real request, signed as a session of
//! > the function's execution role and dispatched into the serving service — whose own
//! > handlers and whose own IAM decision answer it. FSx is one of those services: a call its
//! > caller's identity-based documents allow is served from persisted state (a snapshot of a
//! > stored volume, a user-initiated backup of a stored file system, the tags of either),
//! > while one no readable document allows is refused `AccessDeniedException` naming the
//! > assumed-role session, the action `fsx:<OperationName>` and the ARN the request
//! > addressed, and performs nothing.**
//!
//! A function administering storage is the shape most callers of this service take: the
//! point-in-time snapshot of a volume and the user-initiated backup of a file system a
//! retention schedule calls for are scheduled work, not interactive work, so they are made
//! by a function running under a least-privilege role. That is also why the authorization
//! half is asserted here: the role's documents are what a caller of such a function writes,
//! and a refusal that names the wrong principal, action or resource is what makes them
//! untestable.
//!
//! Five crates have to agree for this to hold — IAM holds the execution role and the
//! documents in force on it, the token service mints the session the handler's calls are
//! signed as, CloudFormation deploys the function running as that role, Lambda runs the
//! handler and supplies it the SDK, and FSx (with EC2, which owns the subnet the file system
//! is placed in) serves the calls and takes the decision — so the suite lives here: a
//! crate-local suite can only ever see one side of it.
//!
//! The rows differ along what the rule generalises over: WHICH actions the document in force
//! names (every action of this service, none of them, this one operation alone), WHICH
//! resource it names (every resource, the snapshots of the volume the call addresses, the
//! snapshots of another volume) and which EFFECT it states (an allow, an allow with an
//! explicit deny beside it). The granted row asserts the whole administration sequence end to
//! end — create, read back by id and by filter, tag, list tags, back up, delete — and what
//! ANOTHER caller then sees of it, so a call that answered without storing anything fails
//! here.
//!
//! The second half pins the CONTRACT those in-function calls ride on, driven as a direct
//! caller of this service: a snapshot is a point in time OF a volume the account holds, so a
//! `VolumeId` naming none is refused `BadRequest` with the sentence AWS words that refusal
//! with — over a table of ids that name no volume, including the one whose file system has
//! since been deleted — while the idempotency token AWS documents for the operation replays
//! the snapshot the first call created and refuses a second call that changed a parameter.

use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, elements, form_encode, opt_element};

/// The Region every request here is signed for, and so the Region every ARN below names.
const REGION: &str = "us-east-1";

/// The account this emulator serves, which every ARN below names.
const ACCOUNT: &str = ::engine::EMULATOR_ACCOUNT_ID;

/// The target prefix FSx's `awsJson1_1` operations are named under
/// (`smithy_query(query="service_info")`: service shape `AWSSimbaAPIService_v20180301`).
const FSX_TARGET_PREFIX: &str = "AWSSimbaAPIService_v20180301";

/// Where Lambda binds the collection a function is read and invoked under.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The execution role every row's call is made as, the function running as it, and the stack
/// that deploys that function.
const ROLE: &str = "xsvc-fsx-fn-admin-role";
const FUNCTION: &str = "xsvc-fsx-fn-admin";
const STACK: &str = "xsvc-fsx-fn-admin-stack";

/// The name of the ONE inline policy the role carries, which each row replaces.
const INLINE_POLICY_NAME: &str = "handler-grants";

/// The principal an execution role has to trust for Lambda to run a function as it.
const LAMBDA_PRINCIPAL: &str = "lambda.amazonaws.com";

/// The runtime and handler the deployed function declares, and how long one invocation is
/// given: well past what a run needs on any host, because what is under test is what the
/// call answered and never how fast an interpreter gets through the handler.
const RUNTIME: &str = "python3.12";
const HANDLER: &str = "index.handler";
const FUNCTION_TIMEOUT: u64 = 120;

/// The `State` a function reports before it may be invoked, and the `StackStatus` its stack
/// reaches.
const ACTIVE: &str = "Active";
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The wire error code and status of an authorization refusal, as the AWS "Common Errors"
/// table publishes them.
const ACCESS_DENIED: &str = "AccessDeniedException";
const ACCESS_DENIED_STATUS: i64 = 403;

/// The snapshot the granted row takes, and the tag it puts on what it created.
const SNAPSHOT_NAME: &str = "nightly-2026-01-01";
const TAG_KEY: &str = "retention";
const TAG_VALUE: &str = "nightly";

/// A volume id of the shape the model fixes (`VolumeId` `^(fsvol-[0-9a-f]{17,})$`,
/// `length 23..23`) that names no volume of this account: what the row granted on ANOTHER
/// volume's snapshots is scoped to.
const OTHER_VOLUME: &str = "fsvol-0ffffffffffffffff";

/// The lifecycle members a snapshot of this service reports
/// (`smithy_query(query="shape", shape="SnapshotLifecycle")`: PENDING | CREATING | DELETING |
/// AVAILABLE | FAILED): a create answers while the snapshot is still `CREATING`, and the
/// clock owes it its way to `AVAILABLE`, so a read taken straight after the create may see
/// either.
const CREATING: &str = "CREATING";
const AVAILABLE: &str = "AVAILABLE";
const DELETING: &str = "DELETING";

/// How often to look again for work the CLOCK owes — a file system becoming available, a
/// stack settling, a function reaching `Active`, a deleted snapshot going — and how long to
/// go on looking. Every wait is on the CONDITION and never on a span, and the deadlines are
/// generous so a loaded host delays the setup instead of deciding an outcome.
const LOOK_AGAIN: Duration = Duration::from_millis(50);
const DEADLINE: Duration = Duration::from_secs(180);

/// The module the deployed function runs.
///
/// It builds its FSx client at module scope, which is where a handler that calls one service
/// builds it, and reports either what the service answered or the whole refusal the SDK
/// handed it — the error code, the sentence and the HTTP status. Only members the answer
/// carried are reported, so nothing of the request is echoed back.
const HANDLER_SOURCE: &str = r#"
import boto3
import botocore.exceptions

fsx = boto3.client("fsx")


def snapshot_of(found):
    return {
        "snapshot_id": found["SnapshotId"],
        "name": found["Name"],
        "volume_id": found["VolumeId"],
        "lifecycle": found["Lifecycle"],
        "snapshot_type": found["SnapshotType"],
        "arn": found["ResourceARN"],
    }


def take_snapshot(event):
    answered = fsx.create_snapshot(
        Name=event["snapshot_name"], VolumeId=event["volume_id"]
    )
    return answered["Snapshot"]


def administer(event):
    reported = {}
    created = take_snapshot(event)
    reported["created"] = snapshot_of(created)
    by_id = fsx.describe_snapshots(SnapshotIds=[created["SnapshotId"]])["Snapshots"]
    reported["by_id"] = [snapshot_of(found) for found in by_id]
    by_volume = fsx.describe_snapshots(
        Filters=[{"Name": "volume-id", "Values": [event["volume_id"]]}]
    )["Snapshots"]
    reported["by_volume"] = [snapshot_of(found) for found in by_volume]
    fsx.tag_resource(
        ResourceARN=created["ResourceARN"],
        Tags=[{"Key": event["tag_key"], "Value": event["tag_value"]}],
    )
    listed = fsx.list_tags_for_resource(ResourceARN=created["ResourceARN"])["Tags"]
    reported["tags"] = {tag["Key"]: tag["Value"] for tag in listed}
    backup = fsx.create_backup(FileSystemId=event["file_system_id"])["Backup"]
    reported["backup"] = {
        "backup_id": backup["BackupId"],
        "lifecycle": backup["Lifecycle"],
        "type": backup["Type"],
    }
    deleted = fsx.delete_snapshot(SnapshotId=created["SnapshotId"])
    reported["deleted"] = {
        "snapshot_id": deleted["SnapshotId"],
        "lifecycle": deleted["Lifecycle"],
    }
    return reported


def handler(event, context):
    try:
        if event["ask"] == "administer":
            answered = administer(event)
        else:
            answered = {"created": snapshot_of(take_snapshot(event))}
    except botocore.exceptions.ClientError as error:
        return {
            "ok": False,
            "code": error.response["Error"]["Code"],
            "message": error.response["Error"]["Message"],
            "status": error.response["ResponseMetadata"]["HTTPStatusCode"],
        }
    return {"ok": True, "answered": answered}
"#;

/// One row: the document in force on the execution role, what the handler asks FSx for, and
/// what IAM makes of it.
struct Row {
    case: &'static str,
    /// The statements the row's inline policy puts in force on the role, beside the log
    /// writes every function's runtime performs.
    statements: Vec<Value>,
    /// Whether the handler runs the whole administration sequence or takes one snapshot.
    administers: bool,
    /// The clause IAM's refusal ends with, or `None` for a call the documents allow.
    refused_because: Option<String>,
}

/// The rows, over the volume `volume_id` names: the resource an FSx snapshot action is
/// judged against is the snapshot it is about, which is named within its volume.
fn rows(volume_id: &str) -> Vec<Row> {
    let create_snapshot = "fsx:CreateSnapshot";
    let snapshots_of = |volume: &str| format!("arn:aws:fsx:{REGION}:{ACCOUNT}:snapshot/{volume}/*");
    vec![
        Row {
            case: "every action of this service on every resource",
            statements: vec![json!({
                "Effect": "Allow",
                "Action": "fsx:*",
                "Resource": "*",
            })],
            administers: true,
            refused_because: None,
        },
        Row {
            case: "no action of this service at all",
            statements: Vec::new(),
            administers: false,
            refused_because: Some(format!(
                "because no identity-based policy allows the {create_snapshot} action"
            )),
        },
        Row {
            case: "the action, on the snapshots of another volume",
            statements: vec![json!({
                "Effect": "Allow",
                "Action": create_snapshot,
                "Resource": snapshots_of(OTHER_VOLUME),
            })],
            administers: false,
            refused_because: Some(format!(
                "because no identity-based policy allows the {create_snapshot} action"
            )),
        },
        Row {
            case: "the action, on the snapshots of the volume the call names",
            statements: vec![json!({
                "Effect": "Allow",
                "Action": create_snapshot,
                "Resource": snapshots_of(volume_id),
            })],
            administers: false,
            refused_because: None,
        },
        Row {
            case: "every action of this service, with an explicit deny on this one",
            statements: vec![
                json!({ "Effect": "Allow", "Action": "fsx:*", "Resource": "*" }),
                json!({ "Effect": "Deny", "Action": create_snapshot, "Resource": "*" }),
            ],
            administers: false,
            refused_because: Some(
                "with an explicit deny in an identity-based policy".to_string(),
            ),
        },
    ]
}

/// The whole emulator over one engine, exactly as the binary assembles it.
fn emulator() -> MultiServiceRouter {
    let engine = aws_emulator_router::new_engine();
    let mut router = aws_emulator_router::build_router(engine);
    // Signature verification is the front door's concern, not this suite's: the credential
    // scope is what routes a request, and the handler's OWN calls are signed by the runtime
    // with the credential its invocation was given.
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` whose credential scope names `signing_name`, which is what routes
/// the request. Its credential is the long-term key this emulator publishes, so every call
/// this suite makes on its own behalf is the account's and not the row's role's.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=0000"
    )
}

/// One HTTP call into the emulator: the status, the headers and the body.
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    signing_name: &str,
    uri: &str,
    content_type: &str,
    headers: &[(&str, &str)],
    body: Vec<u8>,
) -> (u16, http::HeaderMap, Vec<u8>) {
    let mut request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("authorization", authorization(signing_name))
        .header("content-type", content_type);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = router
        .dispatch(
            request
                .body(Bytes::from(body))
                .expect("the test request is well formed"),
        )
        .await;
    let status = response.status().as_u16();
    let (parts, payload) = response.into_parts();
    (status, parts.headers, payload.to_vec())
}

/// One awsQuery call, answered with its status and its XML body.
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
    let (status, _headers, payload) = call(
        router,
        "POST",
        signing_name,
        "/",
        "application/x-www-form-urlencoded",
        &[],
        body.into_bytes(),
    )
    .await;
    (status, String::from_utf8_lossy(&payload).to_string())
}

/// One IAM call that must be served, answered with its XML body.
async fn iam(router: &MultiServiceRouter, action: &str, params: &[(&str, &str)]) -> String {
    let (status, body) = query(router, "iam", "2010-05-08", action, params).await;
    assert_eq!(
        status, 200,
        "setup: IAM {action} must succeed, got {status} with {body}"
    );
    body
}

/// One Amazon EC2 call that must be served, answered with its XML body.
async fn ec2(router: &MultiServiceRouter, action: &str, params: &[(&str, &str)]) -> String {
    let (status, body) = query(router, "ec2", "2016-11-15", action, params).await;
    assert_eq!(
        status, 200,
        "setup: EC2 {action} must succeed, got {status} with {body}"
    );
    body
}

/// One FSx call over its `awsJson1_1` wire, answered with its status and its document.
async fn fsx(
    router: &MultiServiceRouter,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let (status, _headers, payload) = call(
        router,
        "POST",
        "fsx",
        "/",
        "application/x-amz-json-1.1",
        &[(
            "x-amz-target",
            &format!("{FSX_TARGET_PREFIX}.{operation}"),
        )],
        body.to_string().into_bytes(),
    )
    .await;
    let document: Value = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&payload)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&payload).to_string()))
    };
    (status, document)
}

/// One FSx call that must be served, answered with its document.
async fn fsx_ok(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
    let (status, document) = fsx(router, operation, body).await;
    assert_eq!(
        status, 200,
        "setup: FSx {operation} must succeed, got {status} with {document}"
    );
    document
}

/// One restJson1 call to Lambda, answered with its status and its document.
async fn lambda(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Vec<u8>>,
) -> (u16, Value) {
    let (status, _headers, payload) = call(
        router,
        method,
        "lambda",
        uri,
        "application/json",
        &[],
        body.unwrap_or_default(),
    )
    .await;
    let document: Value = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&payload).unwrap_or(Value::Null)
    };
    (status, document)
}

/// A trust policy admitting one service principal.
fn trust_policy(principal: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": principal },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string()
}

/// Put `statements` in force on the execution role as its ONE inline policy, replacing
/// whatever the previous row left there.
///
/// The log writes a function's runtime performs are granted in every row, so no row withholds
/// something that is not about FSx.
async fn put_policy(router: &MultiServiceRouter, statements: &[Value]) {
    let mut every = vec![json!({
        "Effect": "Allow",
        "Action": ["logs:CreateLogGroup", "logs:CreateLogStream", "logs:PutLogEvents"],
        "Resource": "*",
    })];
    every.extend(statements.iter().cloned());
    let document = json!({ "Version": "2012-10-17", "Statement": every }).to_string();
    iam(
        router,
        "PutRolePolicy",
        &[
            ("RoleName", ROLE),
            ("PolicyName", INLINE_POLICY_NAME),
            ("PolicyDocument", &document),
        ],
    )
    .await;
}

/// The template deploying the one function this suite invokes, running as `role_arn`: the
/// inline source is archived into the deployment package by CloudFormation, which is how a
/// function whose handler is written here comes to exist at all.
fn function_stack(role_arn: &str) -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "Administrator": {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "FunctionName": FUNCTION,
                    "Runtime": RUNTIME,
                    "Handler": HANDLER,
                    "Role": role_arn,
                    "Timeout": FUNCTION_TIMEOUT,
                    "Code": { "ZipFile": HANDLER_SOURCE },
                },
            },
        },
    })
    .to_string()
}

/// Look again until the stack reports [`CREATE_COMPLETE`]. Waits on the CONDITION.
async fn wait_for_stack(router: &MultiServiceRouter) {
    let giving_up_at = Instant::now() + DEADLINE;
    let mut last = String::new();
    while Instant::now() < giving_up_at {
        let (status, body) = query(
            router,
            "cloudformation",
            "2010-05-15",
            "DescribeStacks",
            &[("StackName", STACK)],
        )
        .await;
        assert_eq!(
            status, 200,
            "setup: DescribeStacks({STACK}) must succeed, got {status} with {body}"
        );
        if opt_element(&body, "StackStatus").as_deref() == Some(CREATE_COMPLETE) {
            return;
        }
        last = body;
        tokio::time::sleep(LOOK_AGAIN).await;
    }
    panic!("setup: {STACK} never reported {CREATE_COMPLETE}, last {last}");
}

/// Look again until the function reports `Active`, which is the state it cannot be invoked
/// before. Waits on the CONDITION.
async fn wait_for_active(router: &MultiServiceRouter) {
    let giving_up_at = Instant::now() + DEADLINE;
    let mut last = Value::Null;
    while Instant::now() < giving_up_at {
        let (status, configuration) = lambda(
            router,
            "GET",
            &format!("{FUNCTIONS_URI}/{FUNCTION}/configuration"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "setup: GetFunctionConfiguration({FUNCTION}) must succeed, got {status} with \
             {configuration}"
        );
        if configuration["State"] == json!(ACTIVE) {
            return;
        }
        last = configuration;
        tokio::time::sleep(LOOK_AGAIN).await;
    }
    panic!("setup: {FUNCTION} never reported {ACTIVE}, last {last}");
}

/// The file system every row's snapshot is of, and the root volume it was created with: an
/// OpenZFS file system is created WITH a volume, and that volume is what a snapshot is a
/// point in time of.
async fn given_open_zfs_file_system(
    router: &MultiServiceRouter,
    token: &str,
) -> (String, String) {
    let subnets = ec2(router, "DescribeSubnets", &[]).await;
    let subnet = elements(&subnets, "subnetId")
        .into_iter()
        .next()
        .expect("setup: the account must have a default subnet");
    let created = fsx_ok(
        router,
        "CreateFileSystem",
        &json!({
            "ClientRequestToken": token,
            "FileSystemType": "OPENZFS",
            "StorageCapacity": 64,
            "StorageType": "SSD",
            "SubnetIds": [subnet],
            "OpenZFSConfiguration": {
                "DeploymentType": "SINGLE_AZ_1",
                "ThroughputCapacity": 64,
            },
        }),
    )
    .await;
    let file_system_id = created["FileSystem"]["FileSystemId"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let volume_id = created["FileSystem"]["OpenZFSConfiguration"]["RootVolumeId"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        !file_system_id.is_empty() && !volume_id.is_empty(),
        "setup: expected a file system with a root volume, got {created}"
    );

    // The clock owes the file system its way to `AVAILABLE`; a snapshot is taken of a volume
    // of a file system that is up, so the setup waits on that CONDITION.
    let giving_up_at = Instant::now() + DEADLINE;
    loop {
        let described = fsx_ok(
            router,
            "DescribeFileSystems",
            &json!({ "FileSystemIds": [file_system_id] }),
        )
        .await;
        let lifecycle = described["FileSystems"][0]["Lifecycle"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if lifecycle == AVAILABLE {
            return (file_system_id, volume_id);
        }
        assert!(
            Instant::now() < giving_up_at,
            "setup: {file_system_id} never reported {AVAILABLE}, last {described}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Invoke the function with `event` and answer what the invocation reported: the
/// `X-Amz-Function-Error` header and the payload document.
async fn invoke(router: &MultiServiceRouter, case: &str, event: &Value) -> (Option<String>, Value) {
    let (status, headers, payload) = call(
        router,
        "POST",
        "lambda",
        &format!("{FUNCTIONS_URI}/{FUNCTION}/invocations"),
        "application/json",
        &[],
        event.to_string().into_bytes(),
    )
    .await;
    let document: Value = serde_json::from_slice(&payload)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&payload).to_string()));
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from Invoke({FUNCTION}), got {status} with {document}"
    );
    let signal = headers
        .get("x-amz-function-error")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    (signal, document)
}

/// Whether `id` has the shape the model fixes for a snapshot id (`SnapshotId`
/// `^((fs)?volsnap-[0-9a-f]{8,})$`, `length 11..28`).
fn is_well_formed_snapshot_id(id: &str) -> bool {
    let hex = id
        .strip_prefix("fsvolsnap-")
        .or_else(|| id.strip_prefix("volsnap-"));
    hex.is_some_and(|hex| {
        (11..=28).contains(&id.len())
            && hex.len() >= 8
            && hex
                .chars()
                .all(|character| character.is_ascii_digit() || ('a'..='f').contains(&character))
    })
}

/// Whether `id` has the shape the model fixes for a backup id (`BackupId`
/// `^(backup-[0-9a-f]{8,})$`, `length 12..128`).
fn is_well_formed_backup_id(id: &str) -> bool {
    id.strip_prefix("backup-").is_some_and(|hex| {
        (12..=128).contains(&id.len())
            && hex.len() >= 8
            && hex
                .chars()
                .all(|character| character.is_ascii_digit() || ('a'..='f').contains(&character))
    })
}

/// The sentence IAM refuses a request with, which this suite spells out rather than reading
/// from the service that renders it: who was refused, which action, on which resource, and
/// which of IAM's rules withheld the grant.
fn not_authorized(action: &str, resource: &str, reason: &str) -> String {
    format!(
        "User: arn:aws:sts::{ACCOUNT}:assumed-role/{ROLE}/{FUNCTION} is not authorized to \
         perform: {action} on resource: {resource} {reason}"
    )
}

#[tokio::test]
async fn an_in_function_fsx_call_is_served_or_refused_by_the_policies_in_force_on_its_role() {
    let router = emulator();
    let (file_system_id, volume_id) =
        given_open_zfs_file_system(&router, "xsvc-fsx-fn-admin-administered").await;

    let role_arn = element(
        &iam(
            &router,
            "CreateRole",
            &[
                ("RoleName", ROLE),
                ("AssumeRolePolicyDocument", &trust_policy(LAMBDA_PRINCIPAL)),
            ],
        )
        .await,
        "Arn",
    );
    put_policy(&router, &[]).await;
    let (created, body) = query(
        &router,
        "cloudformation",
        "2010-05-15",
        "CreateStack",
        &[
            ("StackName", STACK),
            ("TemplateBody", &function_stack(&role_arn)),
        ],
    )
    .await;
    assert_eq!(
        created, 200,
        "setup: CreateStack({STACK}) must succeed, got {created} with {body}"
    );
    wait_for_stack(&router).await;
    wait_for_active(&router).await;

    let snapshot_resource = format!("arn:aws:fsx:{REGION}:{ACCOUNT}:snapshot/{volume_id}/*");
    let mut created_snapshot: Option<String> = None;
    for row in rows(&volume_id) {
        put_policy(&router, &row.statements).await;
        let ask = if row.administers {
            "administer"
        } else {
            "snapshot"
        };
        let (signal, reported) = invoke(
            &router,
            row.case,
            &json!({
                "ask": ask,
                "file_system_id": file_system_id,
                "volume_id": volume_id,
                "snapshot_name": SNAPSHOT_NAME,
                "tag_key": TAG_KEY,
                "tag_value": TAG_VALUE,
            }),
        )
        .await;
        // What decides a function error is whether the HANDLER returned: a refusal it catches
        // is not an error of the run, in either direction.
        assert_eq!(
            signal, None,
            "case {:?}: expected no function error, got {signal:?} with {reported}",
            row.case
        );

        match &row.refused_because {
            Some(reason) => {
                let expected = not_authorized("fsx:CreateSnapshot", &snapshot_resource, reason);
                assert_eq!(
                    reported["ok"],
                    json!(false),
                    "case {:?}: expected the call to be refused, got {reported}",
                    row.case
                );
                assert_eq!(
                    reported["code"],
                    json!(ACCESS_DENIED),
                    "case {:?}: expected {ACCESS_DENIED}, got {reported}",
                    row.case
                );
                assert_eq!(
                    reported["message"],
                    json!(expected),
                    "case {:?}: expected the message {expected:?}, got {reported}",
                    row.case
                );
                assert_eq!(
                    reported["status"],
                    json!(ACCESS_DENIED_STATUS),
                    "case {:?}: expected HTTP {ACCESS_DENIED_STATUS}, got {reported}",
                    row.case
                );
            }
            None => {
                assert_eq!(
                    reported["ok"],
                    json!(true),
                    "case {:?}: expected the call to be served, got {reported}",
                    row.case
                );
                let snapshot = reported["answered"]["created"].clone();
                let snapshot_id = snapshot["snapshot_id"].as_str().unwrap_or_default();
                assert!(
                    is_well_formed_snapshot_id(snapshot_id),
                    "case {:?}: expected a SnapshotId matching ^((fs)?volsnap-[0-9a-f]{{8,}})$, \
                     got {snapshot}",
                    row.case
                );
                assert_eq!(
                    snapshot["volume_id"],
                    json!(volume_id),
                    "case {:?}: expected the snapshot of {volume_id}, got {snapshot}",
                    row.case
                );
                assert_eq!(
                    snapshot["name"],
                    json!(SNAPSHOT_NAME),
                    "case {:?}: expected the name the call asked for, got {snapshot}",
                    row.case
                );
                assert_eq!(
                    snapshot["arn"],
                    json!(format!(
                        "arn:aws:fsx:{REGION}:{ACCOUNT}:snapshot/{volume_id}/{snapshot_id}"
                    )),
                    "case {:?}: expected the snapshot's ARN within its volume, got {snapshot}",
                    row.case
                );
                let lifecycle = snapshot["lifecycle"].as_str().unwrap_or_default();
                assert!(
                    lifecycle == CREATING || lifecycle == AVAILABLE,
                    "case {:?}: expected a snapshot still becoming available, got {snapshot}",
                    row.case
                );
                if row.administers {
                    assert_administered(row.case, &reported["answered"], &volume_id);
                    created_snapshot = Some(snapshot_id.to_string());
                }
            }
        }
    }

    // Everything the granted handler did is state ANOTHER caller reads: the snapshot it
    // deleted is on its way out, and once the clock has taken it the account holds no such
    // snapshot at all — so the delete really removed a record rather than answering one.
    let deleted = created_snapshot.expect("the granted row must have created a snapshot");
    let giving_up_at = Instant::now() + DEADLINE;
    loop {
        let (status, document) = fsx(
            &router,
            "DescribeSnapshots",
            &json!({ "SnapshotIds": [deleted] }),
        )
        .await;
        if status == 400 {
            // An `awsJson` error code may be namespaced (`com.amazonaws.fsx#X`); a client
            // matches on the shape name.
            let code = document["__type"]
                .as_str()
                .unwrap_or_default()
                .rsplit('#')
                .next()
                .unwrap_or_default()
                .to_string();
            assert_eq!(
                code, "SnapshotNotFound",
                "case \"the deleted snapshot\": expected SnapshotNotFound once the clock has \
                 taken it, got {status} with {document}"
            );
            break;
        }
        let lifecycle = document["Snapshots"][0]["Lifecycle"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert_eq!(
            lifecycle, DELETING,
            "case \"the deleted snapshot\": expected it to report {DELETING} until it is gone, \
             got {document}"
        );
        assert!(
            Instant::now() < giving_up_at,
            "case \"the deleted snapshot\": it never left the account, last {document}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }

    // The backup the granted handler took outlives the invocation too, and the account reads
    // it back under the file system it was taken of.
    let backups = fsx_ok(
        &router,
        "DescribeBackups",
        &json!({
            "Filters": [{ "Name": "file-system-id", "Values": [file_system_id] }],
        }),
    )
    .await;
    let held: Vec<String> = backups["Backups"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|backup| backup["BackupId"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(
        held.len(),
        1,
        "case \"the backup the handler took\": expected the account to hold exactly the one \
         backup of {file_system_id}, got {backups}"
    );
    assert!(
        is_well_formed_backup_id(&held[0]),
        "case \"the backup the handler took\": expected a BackupId matching \
         ^(backup-[0-9a-f]{{8,}})$, got {backups}"
    );
}

/// What the granted handler's whole sequence must have reported: the snapshot read back by
/// id and by filter, the tags it put on it, the backup it took and the delete it ended with.
fn assert_administered(case: &str, answered: &Value, volume_id: &str) {
    let created = answered["created"].clone();
    let snapshot_id = created["snapshot_id"].as_str().unwrap_or_default();
    for (reading, found) in [("by its id", "by_id"), ("by a volume filter", "by_volume")] {
        let read_back = answered[found].as_array().cloned().unwrap_or_default();
        assert_eq!(
            read_back.len(),
            1,
            "case {case:?}: expected the snapshot read back {reading}, got {:?}",
            answered[found]
        );
        assert_eq!(
            read_back[0]["snapshot_id"],
            json!(snapshot_id),
            "case {case:?}: expected the stored snapshot {reading}, got {:?}",
            read_back[0]
        );
        assert_eq!(
            read_back[0]["volume_id"],
            json!(volume_id),
            "case {case:?}: expected the snapshot of {volume_id} {reading}, got {:?}",
            read_back[0]
        );
        assert_eq!(
            read_back[0]["snapshot_type"],
            json!("OPENZFS"),
            "case {case:?}: expected the type of the volume it is of {reading}, got {:?}",
            read_back[0]
        );
    }
    assert_eq!(
        answered["tags"],
        json!({ TAG_KEY: TAG_VALUE }),
        "case {case:?}: expected the tags the handler put on the snapshot, got {:?}",
        answered["tags"]
    );
    let backup = answered["backup"].clone();
    assert!(
        is_well_formed_backup_id(backup["backup_id"].as_str().unwrap_or_default()),
        "case {case:?}: expected a BackupId matching ^(backup-[0-9a-f]{{8,}})$, got {backup}"
    );
    assert_eq!(
        backup["type"],
        json!("USER_INITIATED"),
        "case {case:?}: expected the backup a client asked for to be USER_INITIATED, got \
         {backup}"
    );
    assert_eq!(
        backup["lifecycle"],
        json!(CREATING),
        "case {case:?}: expected a backup that is still being created, got {backup}"
    );
    assert_eq!(
        answered["deleted"],
        json!({ "snapshot_id": snapshot_id, "lifecycle": DELETING }),
        "case {case:?}: expected the delete to answer the snapshot on its way out, got {:?}",
        answered["deleted"]
    );
}

/// The sentence AWS refuses a snapshot of a volume it cannot find with, which carries no
/// identifier: the request already named the one volume it asked about.
const VOLUME_NOT_FOUND_MESSAGE: &str =
    "Unable to create a snapshot because the volume was not found";

/// One FSx call that must be refused, answered with its status, the error code a client
/// matches on and the `Message` the shape carried.
async fn fsx_failure(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &Value,
) -> (u16, String, String) {
    let (status, document) = fsx(router, operation, body).await;
    assert_ne!(
        status, 200,
        "case {case:?}: expected {operation} to be refused, got 200 with {document}"
    );
    // An `awsJson` error code may be namespaced (`com.amazonaws.fsx#X`); a client matches on
    // the shape name.
    let code = document["__type"]
        .as_str()
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string();
    let message = document["Message"].as_str().unwrap_or_default().to_string();
    (status, code, message)
}

/// The root volume of a file system this suite then DELETES, so the id names a volume the
/// account no longer holds: the account's own state decides the refusal, not the id's shape.
async fn given_deleted_file_systems_volume(router: &MultiServiceRouter) -> String {
    let (file_system_id, volume_id) =
        given_open_zfs_file_system(router, "xsvc-fsx-fn-admin-deleted").await;
    fsx_ok(
        router,
        "DeleteFileSystem",
        &json!({
            "ClientRequestToken": "xsvc-fsx-fn-admin-delete",
            "FileSystemId": file_system_id,
        }),
    )
    .await;
    // The clock owes the delete: the file system — and with it the volumes it had — goes when
    // that transition falls due, so the wait is on the CONDITION of the volume being gone.
    let giving_up_at = Instant::now() + DEADLINE;
    loop {
        let (status, document) = fsx(
            router,
            "DescribeVolumes",
            &json!({ "VolumeIds": [volume_id] }),
        )
        .await;
        if status != 200 {
            return volume_id;
        }
        assert!(
            Instant::now() < giving_up_at,
            "setup: the volume of the deleted {file_system_id} never went, last {document}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

#[tokio::test]
async fn a_snapshot_is_of_a_volume_the_account_holds_and_its_token_replays_the_one_it_took() {
    let router = emulator();
    let (_file_system_id, volume_id) =
        given_open_zfs_file_system(&router, "xsvc-fsx-fn-admin-contract").await;
    let gone = given_deleted_file_systems_volume(&router).await;
    // A well-formed id differing from the stored one in its last digit: the same shape, a
    // volume nothing holds.
    let mut nearby = volume_id.clone();
    nearby.pop();
    nearby.push(if volume_id.ends_with('1') { '2' } else { '1' });

    // (case, the VolumeId the create names)
    let refused: &[(&str, &str)] = &[
        ("a volume id no file system of the account carries", OTHER_VOLUME),
        ("the root volume of a file system that has been deleted", &gone),
        ("a well-formed id one digit away from the stored one", &nearby),
    ];
    for (case, volume) in refused {
        let (status, code, message) = fsx_failure(
            &router,
            case,
            "CreateSnapshot",
            &json!({ "Name": SNAPSHOT_NAME, "VolumeId": volume }),
        )
        .await;
        assert_eq!(
            (status, code.as_str(), message.as_str()),
            (400, "BadRequest", VOLUME_NOT_FOUND_MESSAGE),
            "case {case:?}: expected the documented refusal, got {status} {code} {message:?}"
        );
    }

    // The idempotency token AWS documents for this operation: "If a snapshot with the
    // specified client request token exists, and the parameters match, this operation returns
    // the description of the existing snapshot. If a snapshot with the specified client
    // request token exists, and the parameters don't match, this operation returns
    // IncompatibleParameterError."
    let token = "xsvc-fsx-fn-admin-snapshot-token";
    let asked = json!({
        "ClientRequestToken": token,
        "Name": SNAPSHOT_NAME,
        "VolumeId": volume_id,
    });
    let first = fsx_ok(&router, "CreateSnapshot", &asked).await;
    let snapshot_id = first["Snapshot"]["SnapshotId"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        is_well_formed_snapshot_id(&snapshot_id),
        "case \"a snapshot of the stored volume\": expected a SnapshotId matching \
         ^((fs)?volsnap-[0-9a-f]{{8,}})$, got {first}"
    );
    let replayed = fsx_ok(&router, "CreateSnapshot", &asked).await;
    assert_eq!(
        replayed["Snapshot"]["SnapshotId"],
        json!(snapshot_id),
        "case \"the same token with the same parameters\": expected the snapshot the first call \
         created, got {replayed}"
    );
    let (status, code, _message) = fsx_failure(
        &router,
        "the same token with another name",
        "CreateSnapshot",
        &json!({
            "ClientRequestToken": token,
            "Name": "another-name",
            "VolumeId": volume_id,
        }),
    )
    .await;
    assert_eq!(
        (status, code.as_str()),
        (400, "IncompatibleParameterError"),
        "case \"the same token with another name\": expected the documented refusal, got \
         {status} {code}"
    );

    // Only the SHAPE of a listing's request is refused: a `Filter` this listing cannot read
    // as a selection at all is `BadRequest`, whether its name is one the enum does not admit
    // or no name at all.
    // (case, the Filters the listing is asked for, the accepted names the refusal must list)
    let filters: &[(&str, Value, Option<&str>)] = &[
        (
            "a filter carrying no name at all",
            json!([{ "Values": [volume_id] }]),
            Some("file-system-id, volume-id"),
        ),
        (
            "a filter name the modelled enum does not admit",
            json!([{ "Name": "backup-type", "Values": ["USER_INITIATED"] }]),
            None,
        ),
    ];
    for (case, asked, accepted) in filters {
        let (status, code, message) = fsx_failure(
            &router,
            case,
            "DescribeSnapshots",
            &json!({ "Filters": asked }),
        )
        .await;
        assert_eq!(
            (status, code.as_str()),
            (400, "BadRequest"),
            "case {case:?}: expected the documented refusal, got {status} {code} {message:?}"
        );
        if let Some(accepted) = accepted {
            assert!(
                message.contains(accepted),
                "case {case:?}: expected the refusal to name the names this listing accepts \
                 ({accepted}), got {message:?}"
            );
        }
    }

    // A snapshot id this account holds nothing for is reported as missing, with the fixed
    // sentence this error class states for a delete: it names no identifier, the same way
    // the create refusal above ([`VOLUME_NOT_FOUND_MESSAGE`]) names none.
    let unheld = "fsvolsnap-0ffffffffffffffff";
    let (status, code, message) = fsx_failure(
        &router,
        "a delete of a snapshot the account does not hold",
        "DeleteSnapshot",
        &json!({ "SnapshotId": unheld }),
    )
    .await;
    assert_eq!(
        (status, code.as_str(), message.as_str()),
        (
            400,
            "SnapshotNotFound",
            "Unable to delete snapshot because the snapshot is not found"
        ),
        "case \"a delete of a snapshot the account does not hold\": expected the modelled \
         refusal, got {status} {code} {message:?}"
    );
    assert!(
        !message.contains(unheld),
        "case \"a delete of a snapshot the account does not hold\": this class states no id, \
         so {unheld:?} must not appear in {message:?}"
    );
}
