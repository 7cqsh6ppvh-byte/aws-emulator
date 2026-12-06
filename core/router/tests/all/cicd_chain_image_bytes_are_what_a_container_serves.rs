// SPDX-License-Identifier: CC0-1.0

//! What a container of an image the container CI/CD chain BUILT runs and serves: the program
//! that image declares, over the files that image carries.
//!
//! RULE under test: **a container runs what its IMAGE provides — the argument vector the image
//! declares where nothing else names one, over the filesystem the image's own layers carry —
//! so the bytes a build baked into an image are the bytes a client is served at the address the
//! load balancer published, and a path the image holds nothing at is not served.**
//!
//! `ContainerOverride$command` is "the command to send to the container that overrides the
//! DEFAULT COMMAND FROM THE DOCKER IMAGE or the task definition", so an image HAS a program and
//! a container whose revision names none runs it; the Docker and OCI image specifications
//! describe an image's layers as "a changeset of the filesystem", so the files a `COPY`, an
//! `ADD` or a `RUN` of the Dockerfile put in the image are the filesystem that program runs
//! over. Both halves are the REGISTRY's to answer — it holds the manifest the push stored, the
//! configuration blob that names the program and the layer blobs that carry the files — which is
//! why a compute service standing in for a container runtime asks it rather than reading an
//! image itself.
//!
//! Seven crates have to agree for that to hold, which is why this suite lives here: IAM holds
//! the role the build runs as and the one the task pulls as, CodeBuild runs the build whose
//! `docker build` composes the image's filesystem and whose `docker push` uploads it, Amazon ECR
//! holds the image and answers what it declares and carries, CloudWatch Logs holds the build's
//! own account of itself, Amazon EC2 owns the network the task is placed in, Amazon ECS pulls
//! the image and starts the container, and Elastic Load Balancing v2 answers the client at the
//! address it published. Everything is driven through the real operations over ONE shared
//! engine, through the fixtures the suites that own the chain and the load-balanced `awsvpc`
//! topology already keep, so this suite holds no second copy of the network or the front door.
//!
//! The rows differ along what the rule generalises over: WHICH instruction places the bytes
//! (`COPY` of a file the buildspec wrote, `RUN` writing one), WHERE they are placed (a
//! directory of the image's own making, the document root the base image serves), WHICH program
//! serves them (the one the document declares, and the one the base image provides for a
//! document that declares none) and WHETHER the path a health check asks for is one the image
//! holds.

use std::time::{Duration, Instant};

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::cicd_chain_rollout_settles_on_its_built_image as chain;
use crate::ecs_alb_serves_its_awsvpc_tasks_container as topology;
use crate::query_wire::opt_element;

/// The status a client is answered by the address the load balancer published when the image
/// holds the document the request asks for, and the one the load balancer answers for a target
/// that could not answer the request at all.
const OK: u16 = 200;

/// The repository every build of this suite pushes to.
const REPOSITORY: &str = "chain-image-bytes";

/// The project every build of this suite runs under, and the group its logs go to.
const PROJECT: &str = "chain-image-bytes";
const BUILD_LOG_GROUP: &str = "chain-image-bytes-logs";

/// The port every row's container serves on, which is the target group's own port and the
/// `containerPort` the service binds.
const PORT: i64 = 80;

/// How long a row waits for the chain to settle before it calls the step stalled, and how long
/// it leaves before looking again.
///
/// Generous on purpose: the wait ends on the CONDITION — the address answering the image's own
/// bytes — and the deadline is only here so a step that never settles fails the row instead of
/// hanging it.
const DEADLINE: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(100);

/// The buildspec every row's build runs: the Dockerfile and the document the image is to carry
/// travel as Base64-encoded environment variables and are decoded into the working tree, the
/// build logs in to the registry with the password Amazon ECR issues, builds the image with the
/// body as a build argument and pushes it.
///
/// It is this suite's own rather than the chain fixture's, because what these rows vary is what
/// the build puts IN the image: the document is written into the build's context, so a row's
/// Dockerfile can `COPY` it as well as `RUN` a command that writes one.
const BUILDSPEC: &str = "version: 0.2\nphases:\n  pre_build:\n    commands:\n      - 'echo \
                         \"$DOCKERFILE_B64\" | base64 -d > Dockerfile'\n      - 'echo \
                         \"$DOCUMENT_B64\" | base64 -d > page.html'\n      - 'aws ecr \
                         get-login-password --region $AWS_REGION | docker login --username AWS \
                         --password-stdin $REGISTRY'\n  build:\n    commands:\n      - 'docker \
                         build --build-arg \"BODY=$BODY\" -t \"$REPO_URI:$IMAGE_TAG\" .'\n  \
                         post_build:\n    commands:\n      - 'docker push \
                         \"$REPO_URI:$IMAGE_TAG\"'\n";

/// One row: the image the build composes, and what a client is then served.
struct Row {
    case: &'static str,
    /// The tag the push addresses, which is also the row's own family, service, group and load
    /// balancer name.
    name: &'static str,
    /// The Dockerfile the build is run with, which is what decides the image's filesystem and
    /// its program.
    dockerfile: &'static str,
    /// The path the target group health-checks and the client asks for.
    path: &'static str,
    /// A path the image holds NOTHING at, which the same server answers for — never with the
    /// image's own bytes.
    absent: &'static str,
}

/// The document every row's buildspec writes into the build's context, which a `COPY` places in
/// the image.
const DOCUMENT: &str = "CHAIN-IMAGE-BYTES from the context";

const ROWS: [Row; 4] = [
    Row {
        case: "a RUN that writes the body into a directory of the image's own making, served by \
               the small server the document's own command starts",
        name: "ownroot",
        dockerfile: "FROM public.ecr.aws/docker/library/busybox:1.36\nARG BODY\nRUN mkdir -p \
                     /www && printf '%s' \"$BODY\" > /www/index.html\nEXPOSE 80\nCMD \
                     [\"httpd\",\"-f\",\"-p\",\"80\",\"-h\",\"/www\"]\n",
        path: "/",
        absent: "/absent.html",
    },
    Row {
        case: "a COPY of the document the build wrote into its context, served by the \
               interpreter's own HTTP server module the document's command starts",
        name: "copied",
        dockerfile: "FROM public.ecr.aws/docker/library/python:3.12-alpine\nCOPY page.html \
                     /srv/index.html\nEXPOSE 80\nCMD \
                     [\"python3\",\"-m\",\"http.server\",\"80\",\"--directory\",\"/srv\"]\n",
        path: "/",
        absent: "/absent.html",
    },
    Row {
        case: "a COPY into the document root the BASE image serves, run by the program that \
               base provides for a document that declares none",
        name: "ontobase",
        dockerfile: "FROM public.ecr.aws/docker/library/nginx:alpine\nCOPY page.html \
                     /usr/share/nginx/html/index.html\n",
        path: "/",
        absent: "/absent.html",
    },
    Row {
        case: "a document the image holds off the path the health check asks for, which that \
               path is not served",
        name: "offpath",
        dockerfile: "FROM public.ecr.aws/docker/library/busybox:1.36\nARG BODY\nRUN mkdir -p \
                     /www && printf '%s' \"$BODY\" > /www/payload.html\nEXPOSE 80\nCMD \
                     [\"httpd\",\"-f\",\"-p\",\"80\",\"-h\",\"/www\"]\n",
        path: "/payload.html",
        absent: "/",
    },
];

/// The body a row's image carries: the build argument the Dockerfile resolves for a row whose
/// own instruction writes it, and the document the context carried for a row that copies one.
fn expected_body(row: &Row) -> String {
    if row.dockerfile.contains("COPY page.html") {
        return DOCUMENT.to_string();
    }
    format!("CHAIN-IMAGE-BYTES {}", row.name)
}

/// Create the `ip` target group health-checking `path`, the load balancer and the listener that
/// forwards to it, and answer the group's ARN with the address the load balancer published.
async fn front_door(
    router: &MultiServiceRouter,
    network: &topology::Network,
    case: &str,
    name: &str,
    path: &str,
) -> (String, String) {
    let created = topology::elbv2(
        router,
        "CreateTargetGroup",
        &[
            ("Name", name),
            ("Protocol", "HTTP"),
            ("Port", &PORT.to_string()),
            ("TargetType", "ip"),
            ("VpcId", network.vpc.as_str()),
            ("HealthCheckProtocol", "HTTP"),
            ("HealthCheckPath", path),
        ],
    )
    .await;
    let group = opt_element(&created, "TargetGroupArn")
        .unwrap_or_else(|| panic!("case {case:?}: no TargetGroupArn in {created}"));
    let balanced = topology::elbv2(
        router,
        "CreateLoadBalancer",
        &[
            ("Name", &format!("{name}-lb")),
            ("Type", "application"),
            ("Scheme", "internet-facing"),
            ("Subnets.member.1", network.subnets[0].as_str()),
            ("Subnets.member.2", network.subnets[1].as_str()),
            (
                "SecurityGroups.member.1",
                network.load_balancer_group.as_str(),
            ),
        ],
    )
    .await;
    let load_balancer = opt_element(&balanced, "LoadBalancerArn")
        .unwrap_or_else(|| panic!("case {case:?}: no LoadBalancerArn in {balanced}"));
    let dns_name = opt_element(&balanced, "DNSName")
        .unwrap_or_else(|| panic!("case {case:?}: no DNSName in {balanced}"));
    topology::elbv2(
        router,
        "CreateListener",
        &[
            ("LoadBalancerArn", load_balancer.as_str()),
            ("Protocol", "HTTP"),
            ("Port", "80"),
            ("DefaultActions.member.1.Type", "forward"),
            ("DefaultActions.member.1.TargetGroupArn", group.as_str()),
        ],
    )
    .await;
    (group, dns_name)
}

/// Look again at the address the load balancer published until it answers `document` at `path`,
/// and panic with what it last answered where it never does.
async fn served_document(
    router: &MultiServiceRouter,
    case: &str,
    dns_name: &str,
    path: &str,
    document: &str,
) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let answered = topology::get(router, dns_name, path).await;
        if answered.status == OK && answered.body.trim() == document {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the published address to answer {OK} with {document:?} at \
             {path:?}, it last answered {} with {:?}",
            answered.status,
            answered.body
        );
        tokio::time::sleep(POLL).await;
    }
}

// ---------------------------------------------------------------------------
// RULE: a container runs the program its IMAGE declares over the files its IMAGE carries, so
// the bytes a build baked into an image are the bytes the published address serves — and a path
// that image holds nothing at is not answered with them.
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_container_serves_the_bytes_its_image_carries() {
    let router = chain::emulator();
    let setup = "the chain's own resources";
    let network = topology::seed_network(&router).await;
    topology::ecs_ok(
        &router,
        "CreateCluster",
        json!({ "clusterName": topology::CLUSTER }),
    )
    .await;
    let created = chain::ecr_ok(
        &router,
        setup,
        "CreateRepository",
        &json!({ "repositoryName": REPOSITORY }),
    )
    .await;
    let repository_uri = created["repository"]["repositoryUri"]
        .as_str()
        .unwrap_or_else(|| panic!("case {setup:?}: the create reports a repositoryUri: {created}"))
        .to_string();
    let registry = repository_uri
        .split('/')
        .next()
        .unwrap_or(&repository_uri)
        .to_string();
    let build_role = role(&router, "chain-image-bytes-build", chain::CODEBUILD_TRUST).await;
    let execution_role = role(&router, "chain-image-bytes-task", chain::ECS_TASKS_TRUST).await;
    chain::rpc_ok(
        &router,
        setup,
        "logs",
        "Logs_20140328",
        "CreateLogGroup",
        &json!({ "logGroupName": BUILD_LOG_GROUP }),
    )
    .await;
    chain::codebuild_ok(
        &router,
        setup,
        "CreateProject",
        &json!({
            "name": PROJECT,
            "serviceRole": build_role,
            "source": { "type": "NO_SOURCE", "buildspec": BUILDSPEC },
            "artifacts": { "type": "NO_ARTIFACTS" },
            "environment": {
                "type": "LINUX_CONTAINER",
                "image": "aws/codebuild/amazonlinux2-x86_64-standard:5.0",
                "computeType": "BUILD_GENERAL1_SMALL",
                "privilegedMode": true,
            },
            "logsConfig": { "cloudWatchLogs": {
                "status": "ENABLED",
                "groupName": BUILD_LOG_GROUP,
            }},
        }),
    )
    .await;

    for row in &ROWS {
        let case = row.case;
        let body = expected_body(row);
        // The build, whose own `docker build` composes the image's filesystem and whose
        // `docker push` uploads it.
        let started = chain::codebuild_ok(
            &router,
            case,
            "StartBuild",
            &json!({
                "projectName": PROJECT,
                "environmentVariablesOverride": [
                    { "name": "REGISTRY", "value": registry, "type": "PLAINTEXT" },
                    { "name": "REPO_URI", "value": repository_uri, "type": "PLAINTEXT" },
                    { "name": "IMAGE_TAG", "value": row.name, "type": "PLAINTEXT" },
                    { "name": "BODY", "value": body, "type": "PLAINTEXT" },
                    {
                        "name": "DOCKERFILE_B64",
                        "value": aws_smithy_types::base64::encode(row.dockerfile),
                        "type": "PLAINTEXT",
                    },
                    {
                        "name": "DOCUMENT_B64",
                        "value": aws_smithy_types::base64::encode(DOCUMENT),
                        "type": "PLAINTEXT",
                    },
                ],
            }),
        )
        .await;
        let build_id = started["build"]["id"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the start reports a build id: {started}"))
            .to_string();
        let build = chain::settled_build(&router, case, &build_id).await;
        assert_eq!(
            build["buildStatus"].as_str(),
            Some("SUCCEEDED"),
            "case {case:?}: every command of the build exited zero, so the build succeeded, got \
             {build}"
        );

        // What the REGISTRY holds is what the revision pins: the digest of the manifest the
        // push stored.
        let described = chain::ecr_ok(
            &router,
            case,
            "DescribeImages",
            &json!({
                "repositoryName": REPOSITORY,
                "imageIds": [{ "imageTag": row.name }],
            }),
        )
        .await;
        let digest = described["imageDetails"][0]["imageDigest"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case:?}: the registry resolves the pushed tag, got {described}")
            })
            .to_string();

        // The revision pinned to that digest, which overrides NEITHER the entry point nor the
        // command: what the container runs is the image's own program.
        let registered = topology::ecs_ok(
            &router,
            "RegisterTaskDefinition",
            json!({
                "family": row.name,
                "networkMode": "awsvpc",
                "requiresCompatibilities": ["FARGATE"],
                "cpu": "256",
                "memory": "512",
                "executionRoleArn": execution_role,
                "containerDefinitions": [{
                    "name": topology::CONTAINER,
                    "image": format!("{repository_uri}@{digest}"),
                    "essential": true,
                    "portMappings": [{ "containerPort": PORT, "protocol": "tcp" }],
                }],
            }),
        )
        .await;
        let revision = registered["taskDefinition"]["taskDefinitionArn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the registration answers an ARN"))
            .to_string();
        let (group, dns_name) = front_door(&router, &network, case, row.name, row.path).await;
        chain::create_service(&router, &network, row.name, &revision, &group).await;

        // The one thing this suite is about: the client is served the IMAGE's own bytes, at the
        // path the image carries them.
        served_document(&router, case, &dns_name, row.path, &body).await;

        // And a path the image holds nothing at is not answered with them: the same server
        // answers it, so what it reports is its own refusal rather than another document.
        let absent = topology::get(&router, &dns_name, row.absent).await;
        assert!(
            absent.status != OK || !absent.body.contains("CHAIN-IMAGE-BYTES"),
            "case {case:?}: expected {:?} to hold nothing of the image's own, got {} with {:?}",
            row.absent,
            absent.status,
            absent.body
        );
    }
}

/// Create the role `name` trusted by `trust`, allowed every action the chain's roles make, and
/// answer its ARN — through IAM's own API, so the permissions the services read are the ones
/// that service persisted.
async fn role(router: &MultiServiceRouter, name: &str, trust: &str) -> String {
    let mut actions: Vec<&str> = chain::BUILD_ACTIONS.to_vec();
    actions.extend(chain::PULL_ACTIONS);
    chain::role_allowing(router, name, trust, &actions).await
}
