// SPDX-License-Identifier: CC0-1.0

//! What the IMAGE a container runs provides as its program, and what Amazon ECS does with a
//! container whose program is not in it — driven end to end across the services that own the
//! facts: Amazon ECS, Amazon ECR and IAM on one engine.
//!
//! The RULE under test: **a container whose definition names no argument vector runs the one
//! its IMAGE declares, created out of that vector exactly as out of one the definition names —
//! so only a container NOTHING names a program for has no process for the runtime to create and
//! a task of it never starts.** The image declares its
//! program in the `config` object of the configuration document its manifest's `config`
//! descriptor references — that object and its `Entrypoint` and `Cmd` members are all optional
//! in the Docker and OCI image-configuration specifications, so a document naming none of them
//! names no program, which is what `ContainerOverride$command` calls "the default command from
//! the Docker image" being absent.
//!
//! A task whose container nothing names a program for reaches `Task$lastStatus` `STOPPED` with
//! `Task$stopCode` `TaskFailedToStart` (the
//! `TaskStopCode` member for a task that failed before its containers started), a
//! `Task$stoppedReason` under the container runtime's `CannotStartContainerError` class naming
//! what the create failed on, the same sentence as the `Container$reason` of the container it
//! belongs to, NO `Task$startedAt` and no `Container$exitCode` — and still
//! `Container$imageDigest`, because the manifest WAS fetched and digested before the create was
//! attempted. A container whose image DOES declare a program is created and the task RUNS: it
//! reports the instant it started, and what the program then did is the container's own
//! outcome — a program this emulator performs none of produces none, which the container says
//! in its own `reason` while the task goes on running.
//!
//! The same fetch decides the reference FIRST: a reference into a repository of this registry
//! under a tag it holds no image of resolves to nothing, so the task fails to start with the
//! runtime's `CannotPullContainerError` for that reference, no `startedAt` and NO `imageDigest`
//! — and once that same manifest is tagged with the reference's tag, a task of the identical
//! revision resolves the digest the push assigned.
//!
//! Sources: `smithy_query(query="operation",operation="DescribeTasks")` for `Task`'s
//! `lastStatus`, `stopCode`, `stoppedReason`, `startedAt` and `containers`;
//! `smithy_query(query="shape",shape="Container")` for `imageDigest`, `reason` and `exitCode`;
//! `smithy_query(query="shape",shape="TaskStopCode")` for the stop codes;
//! `smithy_query(query="shape",shape="ContainerDefinition")` for `command` and `entryPoint`.
//!
//! The rows differ along what the rule generalises over: the FORM the configuration document
//! takes — one naming each of the two members, one naming both, one carrying an empty `config`
//! object, one carrying no `config` object at all, and one carrying nothing at all. Nothing
//! here reaches into a state struct: every digest asserted is read back through Amazon ECR's
//! own `DescribeImages`, and every task member through `DescribeTasks`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::form_encode;

/// The Region every request below is signed for, and so the Region of every ARN minted for
/// them and of the registry host the references name.
const REGION: &str = "us-east-1";

/// The account this emulator mints its ARNs under, which is also its Amazon ECR registry id.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The cluster every task below is placed in, and the EC2 instance id of the one container
/// instance registered into it: "the EC2 launch type runs your tasks on Amazon EC2 instances
/// registered to your cluster", so a cluster with none has nowhere to place a task.
const CLUSTER: &str = "imageprogram";
const CAPACITY_INSTANCE_ID: &str = "i-0b1c2d3e4f5061728";

/// `Task$lastStatus` of a task that has stopped, and the two `TaskStopCode` members the suite
/// tells apart: the stop of a task Amazon ECS could not create the containers of, and the stop
/// of a task whose essential container ran and exited. Spelled out here rather than imported
/// from a service crate, so a wrong constant in the implementation cannot make this suite pass.
const STOPPED: &str = "STOPPED";
const RUNNING: &str = "RUNNING";
const TASK_FAILED_TO_START: &str = "TaskFailedToStart";
const ESSENTIAL_CONTAINER_EXITED: &str = "EssentialContainerExited";

/// The two error CLASSES the ECS Developer Guide's "Stopped tasks error codes" lists for the
/// two steps a launch takes here: fetching the image, and creating the container out of it.
const CANNOT_PULL_CLASS: &str = "CannotPullContainerError";
const CANNOT_START_CLASS: &str = "CannotStartContainerError";

/// The media types the manifest the pushes below store declares: the Docker image manifest V2
/// schema 2, its configuration descriptor's media type and its layer descriptor's.
const DOCKER_V2_MANIFEST: &str = "application/vnd.docker.distribution.manifest.v2+json";
const DOCKER_CONFIG_MEDIA_TYPE: &str = "application/vnd.docker.container.image.v1+json";
const DOCKER_LAYER_MEDIA_TYPE: &str = "application/vnd.docker.image.rootfs.diff.tar.gzip";

/// How long this suite waits for a task to reach a status, and how often it looks again. Far
/// above the spans a launch and a stop take, and the wait looks for the CONDITION rather than
/// sleeping a fixed stretch, so a loaded machine delays a row instead of breaking it.
const DEADLINE: Duration = Duration::from_secs(120);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// Amazon ECS, both Amazon ECR surfaces and IAM over ONE shared engine, the way
/// `core/router/src/lib.rs` mounts every service: the fetch a launched task's containers need
/// is answered out of the registry's OWN store, and the pull of a private image is decided
/// over the documents IAM holds for the task's execution role.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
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
    router.register_service(
        service_com_amazonaws_ecrpublic_spencerfrontendservice::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 credential scope naming `service`, which is what routes the request. The key id and
/// signature are not credentials: the router above runs with request authentication off, so
/// nothing is verified.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000"
    )
}

/// The status and the parsed body of one response.
fn answered(response: http::Response<Bytes>) -> (u16, Value) {
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&payload)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&payload).into_owned()))
    };
    (status, parsed)
}

/// One `X-Amz-Target` RPC call against the service whose signing name is `signing_name`, which
/// must answer 200.
async fn rpc(
    router: &MultiServiceRouter,
    case: &str,
    signing_name: &str,
    target_prefix: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("authorization", authorization(signing_name))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .body(Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let (status, parsed) = answered(router.dispatch(request).await);
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {signing_name} {operation}, got {status} with \
         {parsed}"
    );
    parsed
}

/// One Amazon ECS call (`awsJson1_1`, `AmazonEC2ContainerServiceV20141113.<Operation>`).
async fn ecs(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    rpc(
        router,
        case,
        "ecs",
        "AmazonEC2ContainerServiceV20141113",
        operation,
        body,
    )
    .await
}

/// One Amazon ECR call (`awsJson1_1`, `AmazonEC2ContainerRegistry_V20150921.<Operation>`).
async fn ecr(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    rpc(
        router,
        case,
        "ecr",
        "AmazonEC2ContainerRegistry_V20150921",
        operation,
        body,
    )
    .await
}

/// One IAM call: a query-protocol service, so `POST /` with the parameters form-encoded.
async fn iam(router: &MultiServiceRouter, case: &str, action: &str, parameters: &[(&str, &str)]) {
    let mut body = format!("Action={action}&Version=2010-05-08");
    for (name, value) in parameters {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", "iam.amazonaws.com")
        .header("authorization", authorization("iam"))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Bytes::from(body))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let rendered = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from IAM {action}, got {status} with {rendered}"
    );
}

/// A string member of a body at `pointer`, or a panic naming the case and what came back.
fn member(case: &str, body: &Value, pointer: &str) -> String {
    body.pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected {pointer} in {body}"))
        .to_string()
}

/// The execution role Amazon ECS pulls as, created through IAM's own API: trusted by this
/// service's task principal, and granted the calls a pull of a private image makes.
async fn execution_role(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"Service": "ecs-tasks.amazonaws.com"},
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    iam(
        router,
        case,
        "CreateRole",
        &[("RoleName", name), ("AssumeRolePolicyDocument", &trust)],
    )
    .await;
    let grant = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": [
                "ecr:GetAuthorizationToken",
                "ecr:BatchGetImage",
                "ecr:GetDownloadUrlForLayer",
                "ecr:BatchCheckLayerAvailability",
            ],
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
            ("PolicyName", "pull"),
            ("PolicyDocument", &grant),
        ],
    )
    .await;
    format!("arn:aws:iam::{ACCOUNT}:role/{name}")
}

/// An EC2 instance identity document, as the agent reads it from the instance metadata
/// service, with the signature a registration presents beside it. Nothing here signs anything:
/// what a signature is OF cannot be checked without the key that produced it.
async fn register_capacity(router: &MultiServiceRouter, case: &str) {
    let document = json!({
        "accountId": ACCOUNT,
        "instanceId": CAPACITY_INSTANCE_ID,
        "region": REGION,
        "instanceType": "m5.large",
        "availabilityZone": format!("{REGION}a"),
    })
    .to_string();
    ecs(
        router,
        case,
        "RegisterContainerInstance",
        &json!({
            "cluster": CLUSTER,
            "instanceIdentityDocument": document,
            "instanceIdentityDocumentSignature": "ZXhhbXBsZQ".repeat(35),
        }),
    )
    .await;
}

/// The content digest of `content`: the `sha256:<hex>` form a registry addresses a blob by,
/// computed here independently of the emulator's own helper.
fn content_digest(content: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("sha256:{}", hex::encode(Sha256::digest(content)))
}

/// Push `content` into `repository` as one blob, through the documented push sequence
/// (`InitiateLayerUpload`, `UploadLayerPart`, `CompleteLayerUpload`), and answer the digest the
/// registry registered it under.
async fn push_blob(
    router: &MultiServiceRouter,
    case: &str,
    repository: &str,
    content: &[u8],
) -> String {
    let opened = ecr(
        router,
        case,
        "InitiateLayerUpload",
        &json!({"repositoryName": repository}),
    )
    .await;
    let upload_id = member(case, &opened, "/uploadId");
    let last = i64::try_from(content.len()).expect("a test blob fits in an i64") - 1;
    ecr(
        router,
        case,
        "UploadLayerPart",
        &json!({
            "repositoryName": repository,
            "uploadId": &upload_id,
            "partFirstByte": 0,
            "partLastByte": last,
            "layerPartBlob": aws_smithy_types::base64::encode(content),
        }),
    )
    .await;
    let digest = content_digest(content);
    let completed = ecr(
        router,
        case,
        "CompleteLayerUpload",
        &json!({
            "repositoryName": repository,
            "uploadId": &upload_id,
            "layerDigests": [&digest],
        }),
    )
    .await;
    member(case, &completed, "/layerDigest")
}

/// A Docker image manifest V2 schema 2 referencing the configuration blob and the one layer
/// blob a push stored, with the sizes the descriptors state.
fn manifest(config: &str, config_size: usize, layer: &str, layer_size: usize) -> String {
    json!({
        "schemaVersion": 2,
        "mediaType": DOCKER_V2_MANIFEST,
        "config": {
            "mediaType": DOCKER_CONFIG_MEDIA_TYPE,
            "digest": config,
            "size": config_size,
        },
        "layers": [{
            "mediaType": DOCKER_LAYER_MEDIA_TYPE,
            "digest": layer,
            "size": layer_size,
        }],
    })
    .to_string()
}

/// Create `repository`, push one layer and the configuration document `configuration` into it,
/// and store a manifest referencing both under `tag` — answering `(the manifest, the digest the
/// registry assigned it)`.
async fn given_image(
    router: &MultiServiceRouter,
    case: &str,
    repository: &str,
    configuration: &str,
    tag: &str,
) -> (String, String) {
    ecr(
        router,
        case,
        "CreateRepository",
        &json!({"repositoryName": repository}),
    )
    .await;
    let layer_bytes = format!("layer of {repository}").into_bytes();
    let layer = push_blob(router, case, repository, &layer_bytes).await;
    let config = push_blob(router, case, repository, configuration.as_bytes()).await;
    let document = manifest(&config, configuration.len(), &layer, layer_bytes.len());
    let stored = ecr(
        router,
        case,
        "PutImage",
        &json!({
            "repositoryName": repository,
            "imageManifest": &document,
            "imageTag": tag,
        }),
    )
    .await;
    let digest = member(case, &stored, "/image/imageId/imageDigest");
    // Read back through the registry's OWN report of what it holds, so the value a container is
    // asserted to report is the registry's and not this suite's.
    let described = ecr(
        router,
        case,
        "DescribeImages",
        &json!({"repositoryName": repository, "imageIds": [{"imageTag": tag}]}),
    )
    .await;
    assert_eq!(
        described
            .pointer("/imageDetails/0/imageDigest")
            .and_then(Value::as_str),
        Some(digest.as_str()),
        "case {case:?}: expected the registry to report the pushed digest, got {described}"
    );
    (document, digest)
}

/// A reference into THIS account's Amazon ECR registry: the host the Amazon ECR User Guide
/// gives for a pull, `<account>.dkr.ecr.<region>.amazonaws.com/<repository>:<tag>`.
fn private_image(repository: &str, tag: &str) -> String {
    format!("{ACCOUNT}.dkr.ecr.{REGION}.amazonaws.com/{repository}:{tag}")
}

/// Register one revision of `family` running `image` as `execution_role`, naming NEITHER a
/// command nor an entry point — so what the container runs is whatever its image declares — and
/// place one task of it, answering the task's ARN.
async fn run(
    router: &MultiServiceRouter,
    case: &str,
    family: &str,
    image: &str,
    execution_role: &str,
) -> String {
    ecs(
        router,
        case,
        "RegisterTaskDefinition",
        &json!({
            "family": family,
            "executionRoleArn": execution_role,
            "containerDefinitions": [{
                "name": "app",
                "image": image,
                "memory": 128,
            }],
        }),
    )
    .await;
    let placed = ecs(
        router,
        case,
        "RunTask",
        &json!({"cluster": CLUSTER, "taskDefinition": family}),
    )
    .await;
    member(case, &placed, "/tasks/0/taskArn")
}

/// Read ONE task back through `DescribeTasks` — the stored record, not the answer of the call
/// that placed it.
async fn describe(router: &MultiServiceRouter, case: &str, task_arn: &str) -> Value {
    let body = ecs(
        router,
        case,
        "DescribeTasks",
        &json!({"cluster": CLUSTER, "tasks": [task_arn]}),
    )
    .await;
    body.pointer("/tasks/0")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected one task back, got {body}"))
}

/// Look at one task until it reports `status`, and answer the record it reported it as.
async fn at_status(
    router: &MultiServiceRouter,
    case: &str,
    task_arn: &str,
    status: &str,
) -> Value {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let task = describe(router, case, task_arn).await;
        if task["lastStatus"].as_str() == Some(status) {
            return task;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the task to reach {status}, it was still {:?}: {task}",
            task["lastStatus"].as_str()
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Look at one task until its first container reports `detail` in what it says about itself,
/// and answer the record it reported it in.
///
/// The detail a container leaves about its own run is written when that run ENDS, and the run
/// is performed beside the task rather than inside the call that placed it — the task is
/// reported running while its container's program runs — so a reader that stopped at the
/// task's status would be asking about a run that has not finished. This waits for the
/// CONDITION the assertions are about, under the same deadline every other wait in this suite
/// uses.
async fn at_container_detail(
    router: &MultiServiceRouter,
    case: &str,
    task_arn: &str,
    detail: &str,
) -> Value {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let task = describe(router, case, task_arn).await;
        let reported = task
            .pointer("/containers/0/reason")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if reported.contains(detail) {
            return task;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the container to report {detail:?} about its run, it \
             reported {reported:?}: {task}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// What the create of a container running the row's image comes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expected {
    /// The image declares neither member, so nothing names a program for the container at all
    /// and there is nothing to exec.
    NothingToExec,
    /// The image declares a program, so the container is created out of it and the task runs.
    /// The row names the first word of that vector, which is the program the container was to
    /// run.
    Started(&'static str),
}

/// One row of the table: the configuration document the row's image carries, and what the
/// create of a container of it then fails on.
struct Row {
    case: &'static str,
    /// The repository and family the row places its own task through, so one row's image says
    /// nothing about another's.
    repository: &'static str,
    family: &'static str,
    /// The bytes the row pushes as the image's configuration blob.
    configuration: &'static str,
    expected: Expected,
}

/// The forms an image configuration takes, spanning what the rule generalises over: a document
/// naming each of the two members and both of them, one naming neither through an empty
/// `config` object, one naming neither because it carries no `config` object at all, and one
/// carrying nothing.
const ROWS: &[Row] = &[
    Row {
        case: "a configuration naming a command",
        repository: "program/command",
        family: "programcommand",
        configuration: r#"{"architecture":"amd64","os":"linux","config":{"Cmd":["/bin/app","--serve"]},"rootfs":{"type":"layers"}}"#,
        expected: Expected::Started("/bin/app"),
    },
    Row {
        case: "a configuration naming an entry point",
        repository: "program/entrypoint",
        family: "programentrypoint",
        configuration: r#"{"architecture":"amd64","os":"linux","config":{"Entrypoint":["/nonexistent"]},"rootfs":{"type":"layers"}}"#,
        expected: Expected::Started("/nonexistent"),
    },
    Row {
        case: "a configuration naming both, the entry point first",
        repository: "program/both",
        family: "programboth",
        configuration: r#"{"config":{"Cmd":["--serve"],"Entrypoint":["/usr/local/bin/serve"]}}"#,
        expected: Expected::Started("/usr/local/bin/serve"),
    },
    Row {
        case: "a configuration carrying an empty configuration object",
        repository: "program/empty",
        family: "programempty",
        configuration: r#"{"architecture":"amd64","os":"linux","config":{},"rootfs":{"type":"layers"}}"#,
        expected: Expected::NothingToExec,
    },
    Row {
        case: "a configuration carrying no configuration object at all",
        repository: "program/absent",
        family: "programabsent",
        configuration: r#"{"architecture":"amd64","os":"linux","rootfs":{"type":"layers"}}"#,
        expected: Expected::NothingToExec,
    },
    Row {
        case: "a configuration carrying nothing at all",
        repository: "program/bare",
        family: "programbare",
        configuration: "{}",
        expected: Expected::NothingToExec,
    },
];

/// The tag every row's image is pushed under.
const PUSHED_TAG: &str = "pushed";

/// RULE: a container whose definition names no argument vector runs the one its IMAGE declares,
/// created out of it exactly as out of one the definition names — so a container of an image
/// that declares a program STARTS, reporting the instant it started and, where this emulator
/// performs no such program, saying so in its own `reason` while the task goes on running; and
/// only a container of an image declaring neither member has no process to create, which stops
/// its task under the stop code of a launch that was never made, with a
/// `CannotStartContainerError` `stoppedReason`, the same reason on the container it belongs to,
/// no `startedAt` — and the manifest digest the fetch resolved either way, because the image WAS
/// fetched before the create was attempted.
#[tokio::test]
async fn an_image_whose_program_is_not_in_it_stops_the_task_before_it_starts() {
    let router = router();
    let fixture = "the estate";
    let role = execution_role(&router, fixture, "imageprogramexecution").await;
    ecs(
        &router,
        fixture,
        "CreateCluster",
        &json!({"clusterName": CLUSTER}),
    )
    .await;
    register_capacity(&router, fixture).await;

    // Every row's image is pushed and every row's task placed BEFORE any of them is read back,
    // so the rows share one pass of the lifecycle rather than each waiting out its own.
    let mut placed: Vec<(&Row, String, String)> = Vec::new();
    for row in ROWS {
        let (_, digest) =
            given_image(&router, row.case, row.repository, row.configuration, PUSHED_TAG).await;
        let image = private_image(row.repository, PUSHED_TAG);
        let task_arn = run(&router, row.case, row.family, &image, &role).await;
        placed.push((row, digest, task_arn));
    }

    for (row, digest, task_arn) in &placed {
        let case = row.case;
        match row.expected {
            Expected::NothingToExec => {
                let task = at_status(&router, case, task_arn, STOPPED).await;
                assert_eq!(
                    task["stopCode"].as_str(),
                    Some(TASK_FAILED_TO_START),
                    "case {case:?}: expected the stop code of a task that never started, got \
                     {task}"
                );
                let reason = task["stoppedReason"].as_str().unwrap_or_default();
                assert!(
                    reason.starts_with(CANNOT_START_CLASS),
                    "case {case:?}: expected a {CANNOT_START_CLASS} stop reason, got {reason:?} \
                     in {task}"
                );
                assert!(
                    !reason.contains("exec:"),
                    "case {case:?}: nothing named a program, so the reason names no exec of one, \
                     got {reason:?}"
                );
                // `Container$reason` is "additional details about a running or stopped
                // container", and the detail about a container Amazon ECS could not create is
                // what kept it from being created.
                assert_eq!(
                    task.pointer("/containers/0/reason").and_then(Value::as_str),
                    Some(reason),
                    "case {case:?}: the container the create failed for carries the same reason, \
                     got {task}"
                );
                assert!(
                    task["startedAt"].is_null(),
                    "case {case:?}: a task Amazon ECS never created the containers of has no \
                     startedAt, got {task}"
                );
                assert!(
                    task.pointer("/containers/0/exitCode").is_none(),
                    "case {case:?}: no process ran, so the container reports no exit code, got \
                     {task}"
                );
                assert_eq!(
                    task.pointer("/containers/0/imageDigest")
                        .and_then(Value::as_str),
                    Some(digest.as_str()),
                    "case {case:?}: the image WAS fetched before the create was attempted, so \
                     the container reports the digest the registry resolved ({digest}), got \
                     {task}"
                );
            }
            Expected::Started(program) => {
                let task = at_status(&router, case, task_arn, RUNNING).await;
                for member in ["stopCode", "stoppedReason"] {
                    assert!(
                        task[member].is_null(),
                        "case {case:?}: expected no {member} on a task whose container was \
                         created, got {task}"
                    );
                }
                assert!(
                    !task["startedAt"].is_null(),
                    "case {case:?}: a task whose containers were created reports the instant it \
                     started, got {task}"
                );
                // What the program the IMAGE declared then did is the container's own outcome:
                // this emulator performs no program of that name, so the container produced
                // none and says so where it reports additional detail about itself. That run
                // is performed beside the running task, so the wait ends on the detail itself.
                let ran = at_container_detail(&router, case, task_arn, program).await;
                assert_eq!(
                    ran.pointer("/containers/0/imageDigest")
                        .and_then(Value::as_str),
                    Some(digest.as_str()),
                    "case {case:?}: the container reports the digest the registry resolved \
                     ({digest}), got {ran}"
                );
            }
        }
    }
}

/// RULE: the refusal above is the IMAGE's program failing to exec, so a container whose own
/// definition names an argument vector is created out of that vector instead and the task runs:
/// it reports the instant it started, and the stop it eventually takes is its essential
/// container's own exit rather than a launch that was never made.
#[tokio::test]
async fn a_container_that_names_its_own_program_is_created_and_runs() {
    let router = router();
    let case = "a container definition naming its own command";
    let repository = "program/named";
    let role = execution_role(&router, case, "namedprogramexecution").await;
    ecs(
        &router,
        case,
        "CreateCluster",
        &json!({"clusterName": CLUSTER}),
    )
    .await;
    register_capacity(&router, case).await;

    // The same image every row above fails to start a container of: what differs is that the
    // container definition names the program, so the image's own is never what is exec'd.
    let configuration = r#"{"architecture":"amd64","os":"linux","config":{"Entrypoint":["/nonexistent"]},"rootfs":{"type":"layers"}}"#;
    let (_, digest) = given_image(&router, case, repository, configuration, PUSHED_TAG).await;
    let image = private_image(repository, PUSHED_TAG);
    ecs(
        &router,
        case,
        "RegisterTaskDefinition",
        &json!({
            "family": "namedprogram",
            "executionRoleArn": &role,
            "containerDefinitions": [{
                "name": "app",
                "image": &image,
                "memory": 128,
                "command": ["sh", "-c", "exit 0"],
            }],
        }),
    )
    .await;
    let placed = ecs(
        &router,
        case,
        "RunTask",
        &json!({"cluster": CLUSTER, "taskDefinition": "namedprogram"}),
    )
    .await;
    let task_arn = member(case, &placed, "/tasks/0/taskArn");
    let task = at_status(&router, case, &task_arn, STOPPED).await;
    assert_eq!(
        task["stopCode"].as_str(),
        Some(ESSENTIAL_CONTAINER_EXITED),
        "case {case:?}: the container was created and its program ran, so the stop is its own \
         exit, got {task}"
    );
    assert!(
        !task["startedAt"].is_null(),
        "case {case:?}: a task whose containers were created reports the instant it started, \
         got {task}"
    );
    assert_eq!(
        task.pointer("/containers/0/imageDigest")
            .and_then(Value::as_str),
        Some(digest.as_str()),
        "case {case:?}: expected the container to report the digest the registry resolved \
         ({digest}), got {task}"
    );
}

/// RULE: the fetch resolves the reference before anything is created, so a reference into a
/// repository of this registry under a tag it holds no image of resolves to nothing: the task
/// fails to start with the runtime's `CannotPullContainerError`, no `startedAt` and NO
/// `imageDigest` — and once that same manifest is stored under the reference's tag, a task of
/// the identical revision resolves the digest the push assigned.
#[tokio::test]
async fn an_unpushed_tag_resolves_to_nothing_until_the_manifest_carries_it() {
    let router = router();
    let case = "a tag the repository holds no image of";
    let repository = "program/retag";
    let unpushed_tag = "unpushed";
    let role = execution_role(&router, case, "retagexecution").await;
    ecs(&router, case, "CreateCluster", &json!({"clusterName": CLUSTER})).await;
    register_capacity(&router, case).await;

    // One image, pushed under one tag, whose configuration declares no program — so what tells
    // the two halves of this rule apart is the FETCH and nothing else.
    let configuration = r#"{"architecture":"amd64","os":"linux","rootfs":{"type":"layers"}}"#;
    let (document, digest) =
        given_image(&router, case, repository, configuration, PUSHED_TAG).await;

    let image = private_image(repository, unpushed_tag);
    let before = run(&router, case, "retagfamily", &image, &role).await;
    let task = at_status(&router, case, &before, STOPPED).await;
    assert_eq!(
        task["stopCode"].as_str(),
        Some(TASK_FAILED_TO_START),
        "case {case:?}: expected the stop code of a task that never started, got {task}"
    );
    let reason = task["stoppedReason"].as_str().unwrap_or_default();
    assert!(
        reason.starts_with(CANNOT_PULL_CLASS),
        "case {case:?}: expected a {CANNOT_PULL_CLASS} stop reason naming the reference, got \
         {reason:?} in {task}"
    );
    assert!(
        reason.contains(&image),
        "case {case:?}: the reason must name the reference that resolved to nothing ({image}), \
         got {reason:?}"
    );
    assert!(
        task["startedAt"].is_null(),
        "case {case:?}: a task whose image was never fetched has no startedAt, got {task}"
    );
    assert_eq!(
        task.pointer("/containers/0/imageDigest")
            .and_then(Value::as_str),
        None,
        "case {case:?}: no manifest was fetched to digest, so the container reports none, got \
         {task}"
    );

    // The SAME manifest, now stored under the tag the reference names: the reference resolves
    // to the image the push already held, so the digest is the one the first push assigned.
    let retagged = ecr(
        &router,
        case,
        "PutImage",
        &json!({
            "repositoryName": repository,
            "imageManifest": &document,
            "imageTag": unpushed_tag,
        }),
    )
    .await;
    assert_eq!(
        retagged
            .pointer("/image/imageId/imageDigest")
            .and_then(Value::as_str),
        Some(digest.as_str()),
        "case {case:?}: re-tagging one manifest stores the same image, got {retagged}"
    );

    let after = run(&router, case, "retagfamilyafter", &image, &role).await;
    let resolved = at_status(&router, case, &after, STOPPED).await;
    assert_eq!(
        resolved.pointer("/containers/0/imageDigest").and_then(Value::as_str),
        Some(digest.as_str()),
        "case {case:?}: the reference now resolves, so the container reports the digest the \
         push assigned ({digest}), got {resolved}"
    );
    let resolved_reason = resolved["stoppedReason"].as_str().unwrap_or_default();
    assert!(
        resolved_reason.starts_with(CANNOT_START_CLASS),
        "case {case:?}: the image resolved, so what failed is the container create, got \
         {resolved_reason:?} in {resolved}"
    );
}

/// The further FORMS an image configuration's two program members take, beside the ones
/// [`ROWS`] spans: each member present but carrying an EMPTY vector, both of them so, and an
/// empty one beside one that does name a program.
///
/// Both members are arrays of strings in the Docker and OCI image-configuration
/// specifications, so a member carrying an array with no element in it names no word of a
/// program — the same thing a document that omits the member says, spelled another way.
const EMPTY_VECTOR_ROWS: &[Row] = &[
    Row {
        case: "a configuration whose command is an empty vector",
        repository: "program/emptycommand",
        family: "programemptycommand",
        configuration: r#"{"architecture":"amd64","os":"linux","config":{"Cmd":[]},"rootfs":{"type":"layers"}}"#,
        expected: Expected::NothingToExec,
    },
    Row {
        case: "a configuration whose entry point and command are both empty vectors",
        repository: "program/emptyboth",
        family: "programemptyboth",
        configuration: r#"{"config":{"Entrypoint":[],"Cmd":[]}}"#,
        expected: Expected::NothingToExec,
    },
    Row {
        case: "a configuration whose entry point is empty and whose command names the program",
        repository: "program/emptyentrypoint",
        family: "programemptyentrypoint",
        configuration: r#"{"config":{"Entrypoint":[],"Cmd":["/opt/report","--once"]}}"#,
        expected: Expected::Started("/opt/report"),
    },
];

/// RULE: what an image declares as its program is what the two members of its configuration's
/// `config` object NAME, so the form they take decides nothing further — a member carrying an
/// empty vector names no word of program, exactly as an omitted member does, and the container
/// is created whenever what the two name between them is a program at all. Whichever way the
/// document spells it, the account the container gives of itself is reached by waiting for the
/// condition it is about: the create is attempted beside the call that placed the task, and the
/// run of a program the create started ends later still.
#[tokio::test]
async fn an_empty_vector_in_a_configuration_names_no_program() {
    let router = router();
    let fixture = "the empty forms";
    let role = execution_role(&router, fixture, "emptyvectorexecution").await;
    ecs(
        &router,
        fixture,
        "CreateCluster",
        &json!({"clusterName": CLUSTER}),
    )
    .await;
    register_capacity(&router, fixture).await;

    // Every row's image is pushed and every row's task placed before any of them is read back,
    // so the rows share one pass of the lifecycle rather than each waiting out its own.
    let mut placed: Vec<(&Row, String, String)> = Vec::new();
    for row in EMPTY_VECTOR_ROWS {
        let (_, digest) =
            given_image(&router, row.case, row.repository, row.configuration, PUSHED_TAG).await;
        let image = private_image(row.repository, PUSHED_TAG);
        let task_arn = run(&router, row.case, row.family, &image, &role).await;
        placed.push((row, digest, task_arn));
    }

    for (row, digest, task_arn) in &placed {
        let case = row.case;
        match row.expected {
            Expected::NothingToExec => {
                let task = at_status(&router, case, task_arn, STOPPED).await;
                assert_eq!(
                    task["stopCode"].as_str(),
                    Some(TASK_FAILED_TO_START),
                    "case {case:?}: expected the stop code of a task that never started, got \
                     {task}"
                );
                let reason = task["stoppedReason"].as_str().unwrap_or_default();
                assert!(
                    reason.starts_with(CANNOT_START_CLASS),
                    "case {case:?}: expected a {CANNOT_START_CLASS} stop reason, got {reason:?} \
                     in {task}"
                );
                assert_eq!(
                    task.pointer("/containers/0/reason").and_then(Value::as_str),
                    Some(reason),
                    "case {case:?}: the container the create failed for carries the same reason, \
                     got {task}"
                );
                assert!(
                    task["startedAt"].is_null(),
                    "case {case:?}: a task Amazon ECS never created the containers of has no \
                     startedAt, got {task}"
                );
                assert!(
                    task.pointer("/containers/0/exitCode").is_none(),
                    "case {case:?}: no process ran, so the container reports no exit code, got \
                     {task}"
                );
                assert_eq!(
                    task.pointer("/containers/0/imageDigest")
                        .and_then(Value::as_str),
                    Some(digest.as_str()),
                    "case {case:?}: the image WAS fetched before the create was attempted, so \
                     the container reports the digest the registry resolved ({digest}), got \
                     {task}"
                );
            }
            Expected::Started(program) => {
                let task = at_status(&router, case, task_arn, RUNNING).await;
                for member in ["stopCode", "stoppedReason"] {
                    assert!(
                        task[member].is_null(),
                        "case {case:?}: expected no {member} on a task whose container was \
                         created, got {task}"
                    );
                }
                assert!(
                    !task["startedAt"].is_null(),
                    "case {case:?}: a task whose containers were created reports the instant it \
                     started, got {task}"
                );
                // The empty member named nothing, so the program is the one the other member
                // named: what the container reports about its own run is reached by waiting for
                // that detail, which the run writes where it ends.
                let ran = at_container_detail(&router, case, task_arn, program).await;
                assert_eq!(
                    ran.pointer("/containers/0/imageDigest")
                        .and_then(Value::as_str),
                    Some(digest.as_str()),
                    "case {case:?}: the container reports the digest the registry resolved \
                     ({digest}), got {ran}"
                );
            }
        }
    }
}
