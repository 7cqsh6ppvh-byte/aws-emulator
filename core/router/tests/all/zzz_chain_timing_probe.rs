// SPDX-License-Identifier: CC0-1.0

//! Every steady state the container CI/CD chain's own polls wait on SETTLES: the chain is
//! driven end to end the way a client drives it — by polling each documented state — and each
//! of those polls reaches a verdict within a bounded wait.
//!
//! RULE under test: **every state this chain's client waits on reaches a terminal value a read
//! reports, so a client that polls it terminates instead of waiting forever.** The states are
//! each service's own and every one of them is read back through that service's own API: an
//! Amazon EC2 VPC and subnet reach `available` (`Vpc$state`, `Subnet$state`), an Elastic Load
//! Balancing v2 load balancer reaches `active` (`LoadBalancerState$code`: "the load balancer is
//! fully set up and ready to route traffic"), a CodeBuild build leaves the non-terminal
//! `IN_PROGRESS` of `StatusType` for `SUCCEEDED`, an Amazon ECS service reaches the
//! `runningCount` it desires with a container reporting `HealthStatus` `HEALTHY` and its
//! deployment's `rolloutState` `COMPLETED` ("when the service reaches a steady state, the
//! deployment transitions to a `COMPLETED` state"), the target group leaves the `initial` of
//! `TargetHealthStateEnum` for `healthy`, the address the load balancer published answers the
//! bytes the image carries, and a deleted service leaves `DRAINING` for the terminal `INACTIVE`
//! ("after all tasks have transitioned to either STOPPING or STOPPED status, the service status
//! moves from DRAINING to INACTIVE").
//!
//! That is the property a chain that never settles takes away: a client polling these states
//! can then tell neither success from refusal nor a limitation from a hung build. So no wait
//! here is a sleep — each looks again until its condition holds or a generous deadline passes,
//! and a deadline that passes fails the row with what the state last reported.
//!
//! The chain is stood up through the fixtures the suites that own it already keep
//! ([`crate::cicd_chain_rollout_settles_on_its_built_image`] for the build half and
//! [`crate::ecs_alb_serves_its_awsvpc_tasks_container`] for the load-balanced `awsvpc`
//! topology), so this suite holds no second copy of the network, the front door or the project;
//! what is its own is the WAIT on each state, asked of the services that own them.

use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cicd_chain_rollout_settles_on_its_built_image as chain;
use crate::ecs_alb_serves_its_awsvpc_tasks_container as topology;
use crate::query_wire::{form_encode, opt_element};

/// The Dockerfile the chain's build runs: a tiny HTTP-serving image that bakes the body into
/// its own filesystem and declares the server that serves it, so what the published address
/// answers is the image's own bytes.
const DOCKERFILE: &str = "FROM public.ecr.aws/docker/library/busybox:1.36\nARG BODY\nRUN mkdir -p \
                          /www && printf '%s' \"$BODY\" > /www/index.html\nEXPOSE \
                          80\nCMD [\"httpd\",\"-f\",\"-p\",\"80\",\"-h\",\"/www\"]\n";

/// The body that build bakes, which the address the load balancer published must answer with.
const BODY: &str = "CHAIN-SETTLES served";

/// The names the row's own resources are created under.
const REPOSITORY: &str = "chain-settles";
const PROJECT: &str = "chain-settles";
const BUILD_LOG_GROUP: &str = "chain-settles-logs";
const SERVICE: &str = "chainsettles";

/// How long ONE state is waited on before the suite calls it stalled, and how long it leaves
/// before looking again. Generous on purpose: the wait ends on the CONDITION, and the deadline
/// is only here so a state that never settles FAILS instead of hanging.
const DEADLINE: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(100);

/// The API version each query-protocol service answers under.
const EC2_API_VERSION: &str = "2016-11-15";
const ELB_API_VERSION: &str = "2015-12-01";

/// Send one query-protocol call to the service `signing` serves, and answer its body.
async fn query(
    router: &MultiServiceRouter,
    signing: &str,
    action: &str,
    version: &str,
    params: &[(&str, &str)],
) -> String {
    let mut body = format!("Action={action}&Version={version}");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = ::http::Request::builder()
        .method("POST")
        .uri(format!("https://{signing}.us-east-1.amazonaws.com/"))
        .header("host", format!("{signing}.us-east-1.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    String::from_utf8_lossy(response.body()).to_string()
}

/// Look again at `state` until `look` answers what it settled at, and fail with what it last
/// reported where it never does.
async fn settles<F, Fut>(state: &str, mut look: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<String, String>>,
{
    let deadline = Instant::now() + DEADLINE;
    loop {
        let last = match look().await {
            Ok(_settled) => return,
            Err(last) => last,
        };
        assert!(
            Instant::now() < deadline,
            "state {state:?}: expected it to settle, it last reported {last}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// `Ok` when `answered` carries `marker`, else `Err` with what it carried — the shape
/// [`settles`] takes.
fn carrying(answered: String, marker: &str) -> Result<String, String> {
    if answered.contains(marker) {
        return Ok(answered);
    }
    Err(answered)
}

// ---------------------------------------------------------------------------
// RULE: every state the chain's client polls settles — the network, the load balancer, the
// build, the service, its deployment, the target and the bytes the published address serves,
// and the service's own end after a delete.
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_state_the_chains_client_polls_settles() {
    let router = chain::emulator();
    let setup = "the chain's own resources";
    let network = topology::seed_network(&router).await;
    topology::ecs_ok(
        &router,
        "CreateCluster",
        json!({ "clusterName": topology::CLUSTER }),
    )
    .await;

    // The network the placement names: a VPC and the subnet the task's interface is attached
    // in, each reaching the state Amazon EC2 reports for one that is ready to be used.
    settles("the VPC reaching available", || async {
        carrying(
            query(
                &router,
                "ec2",
                "DescribeVpcs",
                EC2_API_VERSION,
                &[("VpcId.1", network.vpc.as_str())],
            )
            .await,
            "<state>available</state>",
        )
    })
    .await;
    settles("the subnet reaching available", || async {
        carrying(
            query(
                &router,
                "ec2",
                "DescribeSubnets",
                EC2_API_VERSION,
                &[("SubnetId.1", network.subnets[0].as_str())],
            )
            .await,
            "<state>available</state>",
        )
    })
    .await;

    // The front door: the group the service registers its task in, and the load balancer
    // reaching the state its own model words as ready to route traffic.
    let created = topology::elbv2(
        &router,
        "CreateTargetGroup",
        &[
            ("Name", REPOSITORY),
            ("Protocol", "HTTP"),
            ("Port", "80"),
            ("TargetType", "ip"),
            ("VpcId", network.vpc.as_str()),
            ("HealthCheckProtocol", "HTTP"),
            ("HealthCheckPath", "/"),
        ],
    )
    .await;
    let group = opt_element(&created, "TargetGroupArn")
        .unwrap_or_else(|| panic!("case {setup:?}: no TargetGroupArn in {created}"));
    let balanced = topology::elbv2(
        &router,
        "CreateLoadBalancer",
        &[
            ("Name", "chain-settles-lb"),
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
        .unwrap_or_else(|| panic!("case {setup:?}: no LoadBalancerArn in {balanced}"));
    let dns_name = opt_element(&balanced, "DNSName")
        .unwrap_or_else(|| panic!("case {setup:?}: no DNSName in {balanced}"));
    settles("the load balancer reaching active", || async {
        carrying(
            query(
                &router,
                "elasticloadbalancingv2",
                "DescribeLoadBalancers",
                ELB_API_VERSION,
                &[("LoadBalancerArns.member.1", load_balancer.as_str())],
            )
            .await,
            "<Code>active</Code>",
        )
    })
    .await;
    topology::elbv2(
        &router,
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

    // The registry the build pushes to, the roles the build and the task act as, and the
    // project the build runs under.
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
    let build_role = chain::role_allowing(
        &router,
        "chain-settles-build",
        chain::CODEBUILD_TRUST,
        &chain::BUILD_ACTIONS,
    )
    .await;
    let execution_role = chain::role_allowing(
        &router,
        "chain-settles-task",
        chain::ECS_TASKS_TRUST,
        &chain::PULL_ACTIONS,
    )
    .await;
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
            "source": { "type": "NO_SOURCE", "buildspec": chain::BUILDSPEC },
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

    // The build, which the client polls out of IN_PROGRESS.
    let started = chain::codebuild_ok(
        &router,
        setup,
        "StartBuild",
        &json!({
            "projectName": PROJECT,
            "environmentVariablesOverride": [
                { "name": "REGISTRY", "value": registry, "type": "PLAINTEXT" },
                { "name": "REPO_URI", "value": repository_uri, "type": "PLAINTEXT" },
                { "name": "IMAGE_TAG", "value": "v1", "type": "PLAINTEXT" },
                { "name": "BODY", "value": BODY, "type": "PLAINTEXT" },
                {
                    "name": "DOCKERFILE_B64",
                    "value": aws_smithy_types::base64::encode(DOCKERFILE),
                    "type": "PLAINTEXT",
                },
            ],
        }),
    )
    .await;
    let build_id = started["build"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {setup:?}: the start reports a build id: {started}"))
        .to_string();
    settles("the build leaving IN_PROGRESS for SUCCEEDED", || async {
        let read = chain::codebuild_ok(
            &router,
            setup,
            "BatchGetBuilds",
            &json!({ "ids": [build_id] }),
        )
        .await;
        let build = read["builds"][0].clone();
        match build["buildStatus"].as_str() {
            Some("SUCCEEDED") => Ok(build.to_string()),
            _ => Err(build.to_string()),
        }
    })
    .await;
    let described = chain::ecr_ok(
        &router,
        setup,
        "DescribeImages",
        &json!({ "repositoryName": REPOSITORY, "imageIds": [{ "imageTag": "v1" }] }),
    )
    .await;
    let digest = described["imageDetails"][0]["imageDigest"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {setup:?}: the registry resolves the pushed tag: {described}")
        })
        .to_string();

    // The service on the revision pinned to that digest, with a health check of the
    // container's own beside the target group's.
    let registered = topology::ecs_ok(
        &router,
        "RegisterTaskDefinition",
        json!({
            "family": SERVICE,
            "networkMode": "awsvpc",
            "requiresCompatibilities": ["FARGATE"],
            "cpu": "256",
            "memory": "512",
            "executionRoleArn": execution_role,
            "containerDefinitions": [{
                "name": topology::CONTAINER,
                "image": format!("{repository_uri}@{digest}"),
                "essential": true,
                "portMappings": [{ "containerPort": 80, "protocol": "tcp" }],
                "healthCheck": {
                    "command": ["CMD-SHELL", "exit 0"],
                    "interval": 5,
                    "timeout": 2,
                    "retries": 1,
                },
            }],
        }),
    )
    .await;
    let revision = registered["taskDefinition"]["taskDefinitionArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {setup:?}: the registration answers an ARN"))
        .to_string();
    chain::create_service(&router, &network, SERVICE, &revision, &group).await;

    settles("the service reaching the count it desires", || async {
        let service = chain::describe_service(&router, setup, SERVICE).await;
        match service["runningCount"] == service["desiredCount"] {
            true => Ok(service["runningCount"].to_string()),
            false => Err(service.to_string()),
        }
    })
    .await;
    settles("the container reporting a health verdict", || async {
        let listed = topology::ecs_ok(
            &router,
            "ListTasks",
            json!({ "cluster": topology::CLUSTER, "serviceName": SERVICE,
                    "desiredStatus": "RUNNING" }),
        )
        .await;
        let arns: Vec<String> = listed["taskArns"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|arn| arn.as_str().map(str::to_string))
            .collect();
        if arns.is_empty() {
            return Err(listed.to_string());
        }
        let described = topology::ecs_ok(
            &router,
            "DescribeTasks",
            json!({ "cluster": topology::CLUSTER, "tasks": arns }),
        )
        .await;
        let health = described["tasks"][0]["containers"][0]["healthStatus"].clone();
        match health.as_str() {
            Some("HEALTHY") => Ok(health.to_string()),
            _ => Err(described.to_string()),
        }
    })
    .await;
    settles("the registration leaving initial for a verdict", || async {
        let reported = topology::health(&router, &group).await;
        match reported
            .iter()
            .any(|(_, state)| state == topology::HEALTHY)
        {
            true => Ok(format!("{reported:?}")),
            false => Err(format!("{reported:?}")),
        }
    })
    .await;
    settles("the rollout leaving IN_PROGRESS for COMPLETED", || async {
        let service = chain::describe_service(&router, setup, SERVICE).await;
        match service["deployments"][0]["rolloutState"].as_str() {
            Some("COMPLETED") => Ok(service["deployments"][0].to_string()),
            _ => Err(service.to_string()),
        }
    })
    .await;
    // The one observation the whole chain is FOR: the address the load balancer published
    // answers the bytes the image the build pushed carries — dialled as a client holding that
    // address dials it.
    settles("the published address answering the image's bytes", || async {
        let answered = topology::dialled(setup, &dns_name, "/").await;
        match answered.status == 200 && answered.body.trim() == BODY {
            true => Ok(answered.body),
            false => Err(format!("{} with {:?}", answered.status, answered.body)),
        }
    })
    .await;

    // And the end of the chain: a deleted service leaves DRAINING for the terminal INACTIVE,
    // which is the state a client's teardown waits on.
    topology::ecs_ok(
        &router,
        "DeleteService",
        json!({ "cluster": topology::CLUSTER, "service": SERVICE, "force": true }),
    )
    .await;
    settles("the deleted service leaving DRAINING for INACTIVE", || async {
        let service = chain::describe_service(&router, setup, SERVICE).await;
        match service["status"].as_str() {
            Some("INACTIVE") => Ok(service["status"].to_string()),
            _ => Err(service.to_string()),
        }
    })
    .await;
    // Nothing of the chain is left running: the task the service maintained is gone.
    let listed: Value = topology::ecs_ok(
        &router,
        "ListTasks",
        json!({ "cluster": topology::CLUSTER, "desiredStatus": "RUNNING" }),
    )
    .await;
    assert!(
        listed["taskArns"]
            .as_array()
            .is_some_and(|arns| arns.is_empty()),
        "expected the deleted service's tasks to be gone, got {listed}"
    );
}
