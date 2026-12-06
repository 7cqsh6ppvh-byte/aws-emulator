// SPDX-License-Identifier: CC0-1.0

//! What a FARGATE task reports about the image its container was to run, and how a client
//! tells a reference the registry held from one it did not — driven end to end across the
//! services that own the facts: Amazon ECS, Amazon ECR, Amazon EC2 and IAM on one engine.
//!
//! The RULE under test: **a launched task's image reference is resolved against the registry
//! it names before any container is created, and the task settles terminally either way — so
//! a task whose containers Amazon ECS never started reaches `Task$lastStatus` `STOPPED` with
//! `Task$stopCode` `TaskFailedToStart` and no `Task$startedAt`, and what tells the two
//! failures apart is `Container$imageDigest`: the digest the registry resolved is reported
//! when the reference resolved, and nothing is reported when it did not, because no manifest
//! was fetched to digest.** The reference is resolved against the registry's index AT THE
//! LAUNCH, so the identical revision placed again once that index carries the reference
//! resolves it.
//!
//! Which matters because this is the canonical way a broken image reference is diagnosed: the
//! task is placed, the client polls for a terminal status, and reads the stop code and the
//! absent digest to tell a tag nothing was ever pushed under from an image that was fetched
//! and failed later. A placement that never settles makes a misconfigured reference look
//! exactly like a healthy one, and a digest reported for a manifest nothing resolved would
//! hide the difference the other way round.
//!
//! Sources: `smithy_query(query="operation",operation="DescribeTasks")` for `Task`'s
//! `lastStatus`, `stopCode`, `stoppedReason`, `startedAt` and `containers`;
//! `smithy_query(query="shape",shape="Container")` for `imageDigest` and `reason`;
//! `smithy_query(query="shape",shape="TaskStopCode")` for the stop codes;
//! `smithy_query(query="shape",shape="AwsVpcConfiguration")` for `assignPublicIp`.
//!
//! This suite lives beside the router because the rule spans four services, each owning one
//! part of the outcome and all mounted on ONE shared engine as `core/router/src/lib.rs`
//! mounts them: Amazon ECR owns the repository, the blobs and the index the reference is
//! resolved against, Amazon EC2 owns the subnet whose route the placement reaches the registry
//! over, IAM owns the execution role the pull is made as, and Amazon ECS owns the task and the
//! terminal record it stops with. Every fact is created through the owning service's own API,
//! every digest asserted is read back through Amazon ECR's own `DescribeImages`, and every
//! task member through `DescribeTasks`.
//!
//! The rows differ along what the rule generalises over: HOW the reference addresses the image
//! (by tag, by digest) and WHAT the registry's index holds for it at the launch (the manifest
//! the push stored, a tag nothing was pushed under, a well-formed digest nothing is held
//! under) — and then the same reference the index did not hold is placed once more after the
//! push re-tags that manifest with it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The ONE percent-encoder and element reader this test crate keeps for query suites
// (`all/query_wire.rs`: "Nothing new should write another one — call this module").
use crate::query_wire::{element, form_encode};

/// The Region every request below is signed for, and so the Region of every ARN minted for
/// them and of the registry host the references name.
const REGION: &str = "us-west-2";

/// The account this emulator serves, which is also its Amazon ECR registry id.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The EC2 API version a client sends in an ec2Query body.
const EC2_API_VERSION: &str = "2016-11-15";

/// The `X-Amz-Target` prefixes of the two `awsJson1_1` services called below.
const ECS_TARGET_PREFIX: &str = "AmazonEC2ContainerServiceV20141113";
const ECR_TARGET_PREFIX: &str = "AmazonEC2ContainerRegistry_V20150921";

/// The cluster every task below is placed in, and the one container each revision declares.
const CLUSTER: &str = "fargatepull";
const CONTAINER: &str = "app";

/// The repository the rows pull from, the tag the push below stores the manifest under, and a
/// tag nothing is ever pushed under until the re-tag at the end of the table.
const REPOSITORY: &str = "fargatepull/service";
const HELD_TAG: &str = "build_main";
const UNHELD_TAG: &str = "build_latest";

/// A well-formed `sha256:<64 hex>` no image of the repository is held under: the other way a
/// reference addresses an image, and one no push below makes resolvable.
const ABSENT_DIGEST: &str =
    "sha256:0000000000000000000000000000000000000000000000000000000000000000";

/// The execution role Amazon ECS makes the pull as.
const EXECUTION_ROLE: &str = "fargatepullexecution";

/// `Task$lastStatus` of a task that has stopped, and the `TaskStopCode` member for a task that
/// failed before its containers started. Spelled out here rather than imported from a service
/// crate, so a wrong constant in the implementation cannot make this suite pass.
const STOPPED: &str = "STOPPED";
const TASK_FAILED_TO_START: &str = "TaskFailedToStart";

/// The two error CLASSES the ECS Developer Guide's "Stopped tasks error codes" lists for the
/// two steps a launch takes: fetching the image, and creating the container out of it.
const CANNOT_PULL_CLASS: &str = "CannotPullContainerError";
const CANNOT_START_CLASS: &str = "CannotStartContainerError";

/// The media types the manifest the push stores declares: the Docker image manifest V2 schema
/// 2, its configuration descriptor's media type and its layer descriptor's.
const DOCKER_V2_MANIFEST: &str = "application/vnd.docker.distribution.manifest.v2+json";
const DOCKER_CONFIG_MEDIA_TYPE: &str = "application/vnd.docker.container.image.v1+json";
const DOCKER_LAYER_MEDIA_TYPE: &str = "application/vnd.docker.image.rootfs.diff.tar.gzip";

/// The configuration document the pushed image carries: one naming NEITHER `Entrypoint` nor
/// `Cmd`, both of which the Docker and OCI image-configuration specifications make optional —
/// so the image declares no program, and a container of it cannot be created even once the
/// manifest has been fetched. That is what makes the digest, and not the stop code, the thing
/// that tells a resolved reference from an unresolved one.
const CONFIGURATION: &str = r#"{"architecture":"amd64","os":"linux","rootfs":{"type":"layers"}}"#;

/// How long a row waits for the clock-owed moves it depends on — the provisioning a Fargate
/// placement owes, the fetch and the stop that follows — and how often it looks again.
/// Generous on purpose, by an order of magnitude over the spans themselves: the wait is for the
/// CONDITION, and the deadline is only here so a failure is a failure rather than a hang.
const POLL_BUDGET: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Amazon ECS, Amazon ECR, Amazon EC2 and IAM over ONE shared engine, the way
/// `core/router/src/lib.rs` mounts every service. Each claims only requests scoped to its own
/// signing name, so no call below is routed any differently for their presence.
fn emulator() -> MultiServiceRouter {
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
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 credential scope naming `signing_name`, which is what routes the request here. The
/// key id and the signature are not credentials: the router runs with request authentication
/// off, so nothing is verified.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=0000"
    )
}

/// One `X-Amz-Target` RPC call that must answer 200, as its parsed body.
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
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed: Value = if payload.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(&payload)
            .unwrap_or_else(|_| json!({"__unparsed": String::from_utf8_lossy(&payload)}))
    };
    assert_eq!(
        status, 200,
        "case {case:?}: expected {signing_name} {operation} to answer 200, got {status} with \
         {parsed}"
    );
    parsed
}

/// One Amazon ECS call that must be served.
async fn ecs(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    rpc(router, case, "ecs", ECS_TARGET_PREFIX, operation, body).await
}

/// One Amazon ECR call that must be served: the repository, its blobs and its index are built
/// through that service's OWN API.
async fn ecr(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    rpc(router, case, "ecr", ECR_TARGET_PREFIX, operation, body).await
}

/// One form-encoded query-protocol call that must be served, as its XML body.
async fn query(
    router: &MultiServiceRouter,
    case: &str,
    signing_name: &str,
    host: &str,
    version: &str,
    action: &str,
    params: &[(&str, &str)],
) -> String {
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
        .header("host", host)
        .header("authorization", authorization(signing_name))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Bytes::from(body))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let rendered = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: expected {signing_name} {action} to answer 200, got {status} with \
         {rendered}"
    );
    rendered
}

/// One ec2Query action that must be served.
async fn ec2(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    params: &[(&str, &str)],
) -> String {
    query(
        router,
        case,
        "ec2",
        &format!("ec2.{REGION}.amazonaws.com"),
        EC2_API_VERSION,
        action,
        params,
    )
    .await
}

/// One IAM action that must be served.
async fn iam(router: &MultiServiceRouter, case: &str, action: &str, params: &[(&str, &str)]) {
    query(
        router,
        case,
        "iam",
        "iam.amazonaws.com",
        "2010-05-08",
        action,
        params,
    )
    .await;
}

/// A string member of a body at `pointer`, or a panic naming the case and what came back.
fn member(case: &str, body: &Value, pointer: &str) -> String {
    body.pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected {pointer} in {body}"))
        .to_string()
}

/// A PUBLIC subnet, built through Amazon EC2's own operations: "to use an internet gateway,
/// your subnet's route table must contain a route that directs internet-bound traffic to the
/// internet gateway" (Amazon VPC User Guide), which is the path a task given a public address
/// reaches the registry over.
async fn public_subnet(router: &MultiServiceRouter, case: &str) -> String {
    let vpc = element(
        &ec2(router, case, "CreateVpc", &[("CidrBlock", "10.80.0.0/16")]).await,
        "vpcId",
    );
    let subnet = element(
        &ec2(
            router,
            case,
            "CreateSubnet",
            &[
                ("VpcId", &vpc),
                ("CidrBlock", "10.80.1.0/24"),
                ("AvailabilityZone", &format!("{REGION}a")),
            ],
        )
        .await,
        "subnetId",
    );
    let gateway = element(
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
    let table = element(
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
    subnet
}

/// The execution role Amazon ECS pulls as, created through IAM's own API: trusted by this
/// service's task principal, and granted the calls a pull of a private image makes
/// (`TaskDefinition$executionRoleArn` is "the task execution role that grants the Amazon ECS
/// container agent permission to make Amazon Web Services API calls on your behalf").
async fn execution_role(router: &MultiServiceRouter, case: &str) -> String {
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
        &[
            ("RoleName", EXECUTION_ROLE),
            ("AssumeRolePolicyDocument", &trust),
        ],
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
            ("RoleName", EXECUTION_ROLE),
            ("PolicyName", "pull"),
            ("PolicyDocument", &grant),
        ],
    )
    .await;
    format!("arn:aws:iam::{ACCOUNT}:role/{EXECUTION_ROLE}")
}

/// The content digest of `content`: the `sha256:<hex>` form a registry addresses a blob by,
/// computed here independently of the emulator's own helper.
fn content_digest(content: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("sha256:{}", hex::encode(Sha256::digest(content)))
}

/// Push `content` into the repository as one blob, through the documented push sequence
/// (`InitiateLayerUpload`, `UploadLayerPart`, `CompleteLayerUpload`), and answer the digest the
/// registry registered it under.
async fn push_blob(router: &MultiServiceRouter, case: &str, content: &[u8]) -> String {
    let opened = ecr(
        router,
        case,
        "InitiateLayerUpload",
        &json!({"repositoryName": REPOSITORY}),
    )
    .await;
    let upload_id = member(case, &opened, "/uploadId");
    let last = i64::try_from(content.len()).expect("a test blob fits in an i64") - 1;
    ecr(
        router,
        case,
        "UploadLayerPart",
        &json!({
            "repositoryName": REPOSITORY,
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
            "repositoryName": REPOSITORY,
            "uploadId": &upload_id,
            "layerDigests": [&digest],
        }),
    )
    .await;
    member(case, &completed, "/layerDigest")
}

/// The image the table pulls: the manifest stored under [`HELD_TAG`] and the digest the
/// registry assigned it.
struct Image {
    manifest: String,
    digest: String,
}

/// Create the repository, push one layer and the configuration document into it, and store a
/// Docker image manifest V2 schema 2 referencing both under [`HELD_TAG`]. Nothing is pushed
/// under [`UNHELD_TAG`].
async fn given_image(router: &MultiServiceRouter, case: &str) -> Image {
    ecr(
        router,
        case,
        "CreateRepository",
        &json!({"repositoryName": REPOSITORY}),
    )
    .await;
    let layer_bytes = format!("layer of {REPOSITORY}").into_bytes();
    let layer = push_blob(router, case, &layer_bytes).await;
    let config = push_blob(router, case, CONFIGURATION.as_bytes()).await;
    let manifest = json!({
        "schemaVersion": 2,
        "mediaType": DOCKER_V2_MANIFEST,
        "config": {
            "mediaType": DOCKER_CONFIG_MEDIA_TYPE,
            "digest": config,
            "size": CONFIGURATION.len(),
        },
        "layers": [{
            "mediaType": DOCKER_LAYER_MEDIA_TYPE,
            "digest": layer,
            "size": layer_bytes.len(),
        }],
    })
    .to_string();
    let stored = ecr(
        router,
        case,
        "PutImage",
        &json!({
            "repositoryName": REPOSITORY,
            "imageManifest": &manifest,
            "imageTag": HELD_TAG,
        }),
    )
    .await;
    let digest = member(case, &stored, "/image/imageId/imageDigest");
    // Read back through the registry's OWN report of what it holds, so the value a container is
    // asserted to report is the registry's and not this suite's reading of the manifest.
    let described = ecr(
        router,
        case,
        "DescribeImages",
        &json!({"repositoryName": REPOSITORY, "imageIds": [{"imageTag": HELD_TAG}]}),
    )
    .await;
    assert_eq!(
        member(case, &described, "/imageDetails/0/imageDigest"),
        digest,
        "case {case:?}: expected the registry to report the digest the push assigned, got \
         {described}"
    );
    Image { manifest, digest }
}

/// An image reference into this account's Amazon ECR registry addressing `identifier` of
/// [`REPOSITORY`]: `<account>.dkr.ecr.<region>.amazonaws.com/<repository>[:<tag>|@<digest>]`
/// (Amazon ECR User Guide, the registry URI a pull uses).
fn image(identifier: &str) -> String {
    format!("{ACCOUNT}.dkr.ecr.{REGION}.amazonaws.com/{REPOSITORY}{identifier}")
}

/// Register one FARGATE `awsvpc` revision of `family` whose one container runs `image` as
/// `role`, naming no command of its own — so what the container would run is whatever its
/// image declares.
async fn register(
    router: &MultiServiceRouter,
    case: &str,
    family: &str,
    image: &str,
    role: &str,
) {
    ecs(
        router,
        case,
        "RegisterTaskDefinition",
        &json!({
            "family": family,
            "networkMode": "awsvpc",
            "requiresCompatibilities": ["FARGATE"],
            "cpu": "256",
            "memory": "512",
            "executionRoleArn": role,
            "containerDefinitions": [{
                "name": CONTAINER,
                "image": image,
                "essential": true,
            }],
        }),
    )
    .await;
}

/// Place one task of `family` on the FARGATE launch type in `subnet_id`, given a public
/// address, and answer its ARN.
async fn run(router: &MultiServiceRouter, case: &str, family: &str, subnet_id: &str) -> String {
    let placed = ecs(
        router,
        case,
        "RunTask",
        &json!({
            "cluster": CLUSTER,
            "taskDefinition": family,
            "launchType": "FARGATE",
            "networkConfiguration": {
                "awsvpcConfiguration": {
                    "subnets": [subnet_id],
                    "assignPublicIp": "ENABLED",
                },
            },
        }),
    )
    .await;
    member(case, &placed, "/tasks/0/taskArn")
}

/// Look at one task until it reaches the terminal `STOPPED` status, and answer the record it
/// stopped as. The wait is for the CONDITION, bounded only so a failure is a failure rather
/// than a hang.
async fn stopped(router: &MultiServiceRouter, case: &str, task_arn: &str) -> Value {
    let deadline = Instant::now() + POLL_BUDGET;
    loop {
        let body = ecs(
            router,
            case,
            "DescribeTasks",
            &json!({"cluster": CLUSTER, "tasks": [task_arn]}),
        )
        .await;
        let task = body
            .pointer("/tasks/0")
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: expected one task back, got {body}"));
        if task["lastStatus"].as_str() == Some(STOPPED) {
            return task;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the task to settle to {STOPPED}, it was still {:?}: {task}",
            task["lastStatus"].as_str()
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// What the registry's index answered the row's reference with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Resolved {
    /// The index held the reference, so the manifest was fetched and digested before the
    /// container create was attempted.
    Manifest,
    /// The index held nothing for it, so nothing was fetched at all.
    Nothing,
}

/// One row the table reads back: the reference its revision runs, the task it placed, and what
/// the registry answered that reference with.
struct Placed {
    case: &'static str,
    image: String,
    task_arn: String,
    resolved: Resolved,
}

/// RULE: a launched task's image reference is resolved against the registry's index before any
/// container is created, and the task settles terminally either way — `STOPPED` under the stop
/// code of a launch that was never made, with no `startedAt` — so what tells a reference the
/// index held from one it did not is the container's `imageDigest`: the digest the registry
/// resolved when it held it, and none when it did not. The identical revision placed again
/// once the index carries the reference resolves it.
#[tokio::test]
async fn a_fargate_tasks_image_digest_is_present_only_when_the_registry_resolved_it() {
    let setup = "the estate";
    let router = emulator();
    let subnet = public_subnet(&router, setup).await;
    let role = execution_role(&router, setup).await;
    ecs(
        &router,
        setup,
        "CreateCluster",
        &json!({"clusterName": CLUSTER}),
    )
    .await;
    let held = given_image(&router, setup).await;

    let by_held_tag = image(&format!(":{HELD_TAG}"));
    let by_held_digest = image(&format!("@{}", held.digest));
    let by_unheld_tag = image(&format!(":{UNHELD_TAG}"));
    let by_absent_digest = image(&format!("@{ABSENT_DIGEST}"));
    let rows = [
        (
            "the tag the push stored the manifest under",
            "fargatepullheldtag",
            &by_held_tag,
            Resolved::Manifest,
        ),
        (
            "the digest the push assigned that manifest",
            "fargatepullhelddigest",
            &by_held_digest,
            Resolved::Manifest,
        ),
        (
            "a tag nothing was ever pushed under",
            "fargatepullunheldtag",
            &by_unheld_tag,
            Resolved::Nothing,
        ),
        (
            "a digest no image of the repository is held under",
            "fargatepullabsentdigest",
            &by_absent_digest,
            Resolved::Nothing,
        ),
    ];

    // Every revision is registered and every task placed BEFORE any of them is read back, so
    // the rows share one pass of the lifecycle rather than each waiting out its own.
    let mut placed = Vec::new();
    for (case, family, reference, resolved) in rows {
        register(&router, case, family, reference, &role).await;
        let task_arn = run(&router, case, family, &subnet).await;
        placed.push(Placed {
            case,
            image: reference.clone(),
            task_arn,
            resolved,
        });
    }
    for row in &placed {
        assert_task(&router, row, &held.digest).await;
    }

    // The SAME manifest, now stored under the tag the third row's reference names: the index is
    // what a reference is resolved against, so the identical revision placed again resolves the
    // image that push already held — under the digest the FIRST push assigned it.
    let retag = "the same revision, once the manifest carries the tag it names";
    let retagged = ecr(
        &router,
        retag,
        "PutImage",
        &json!({
            "repositoryName": REPOSITORY,
            "imageManifest": &held.manifest,
            "imageTag": UNHELD_TAG,
        }),
    )
    .await;
    assert_eq!(
        member(retag, &retagged, "/image/imageId/imageDigest"),
        held.digest,
        "case {retag:?}: re-tagging one manifest stores the same image, got {retagged}"
    );
    let task_arn = run(&router, retag, "fargatepullunheldtag", &subnet).await;
    assert_task(
        &router,
        &Placed {
            case: retag,
            image: by_unheld_tag.clone(),
            task_arn,
            resolved: Resolved::Manifest,
        },
        &held.digest,
    )
    .await;
}

/// Read one placed task back once it has settled, and assert what the rule says of it.
async fn assert_task(router: &MultiServiceRouter, placed: &Placed, held_digest: &str) {
    let Placed {
        case,
        image,
        task_arn,
        resolved,
    } = placed;
    let task = stopped(router, case, task_arn).await;
    let container = task
        .pointer("/containers/0")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected the task's one container, got {task}"));

    // Either way the containers were never started, so the stop is the one a launch that was
    // never made earns and the task reports no instant it started at.
    assert_eq!(
        task["stopCode"].as_str(),
        Some(TASK_FAILED_TO_START),
        "case {case:?}: expected the stop code of a task that never started, got {task}"
    );
    assert!(
        task["startedAt"].is_null(),
        "case {case:?}: a task whose containers never started reports no startedAt, got {task}"
    );
    assert!(
        container["exitCode"].is_null(),
        "case {case:?}: no process ran, so the container reports no exit code, got {container}"
    );

    // What differs is the digest, and the step of the launch the failure belongs to.
    let (expected_digest, expected_class) = match resolved {
        Resolved::Manifest => (Some(held_digest), CANNOT_START_CLASS),
        Resolved::Nothing => (None, CANNOT_PULL_CLASS),
    };
    assert_eq!(
        container["imageDigest"].as_str(),
        expected_digest,
        "case {case:?}: expected the container of {image} to report {expected_digest:?} as the \
         manifest digest the registry resolved, got {container}"
    );
    let reason = task["stoppedReason"].as_str().unwrap_or_default();
    assert!(
        reason.starts_with(expected_class),
        "case {case:?}: expected a {expected_class} stop reason for {image}, got {reason:?} in \
         {task}"
    );
    if *resolved == Resolved::Nothing {
        assert!(
            reason.contains(image),
            "case {case:?}: the reason must name the reference that resolved to nothing \
             ({image}), got {reason:?}"
        );
    }
    // The failure is one container's, so it is reported on the container that runs that image
    // too (`Container$reason` is "additional details about a running or stopped container").
    assert_eq!(
        container["reason"].as_str(),
        Some(reason),
        "case {case:?}: expected the container to carry the same reason, got {container}"
    );
}
