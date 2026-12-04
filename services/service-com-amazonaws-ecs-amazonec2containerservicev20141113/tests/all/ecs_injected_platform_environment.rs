// SPDX-License-Identifier: CC0-1.0

//! The PLATFORM ENVIRONMENT Amazon ECS runs a launched container with, driven end to end over
//! the wire.
//!
//! # The rule under test
//!
//! > A container of a task Amazon ECS launched runs with variables the PLATFORM supplies, on
//! > top of the ones its own container definition lists (`ContainerDefinition$environment`,
//! > "the environment variables to pass to a container"): `AWS_EXECUTION_ENV` states the
//! > execution environment of the infrastructure the task was placed on — `Task$launchType` is
//! > "the infrastructure where your task runs on" — as `AWS_ECS_` followed by that
//! > infrastructure, and `AWS_REGION` and `AWS_DEFAULT_REGION` both state the Region the task
//! > runs in, which are the two variables an AWS SDK inside the container resolves its Region
//! > from. A name the revision's own `environment` or the launch's
//! > `ContainerOverride$environment` spells is what the container's process sees for it
//! > instead, exactly as for every other variable Amazon ECS injects.
//!
//! # What the rows span
//!
//! WHICH infrastructure the task is placed on (Fargate by launch type, Fargate through the
//! capacity provider every account holds, the Amazon EC2 capacity registered to the cluster, an
//! external instance's, and a placement that names no infrastructure at all), WHICH Region the
//! task runs in (three, one of them the one the other rows run in), and whether the revision or
//! the launch spells one of these names ITSELF — the boundary where the platform's value is not
//! what the process sees.
//!
//! Nothing is read off the store: each row's container is a program that echoes the three
//! variables, its output travels through the `awslogs` driver into CloudWatch Logs' own store,
//! and every row reads it back through that service's own `GetLogEvents`. Every clock-owed move
//! is POLLED for until it holds.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    iam, identity_document_signature, list, logs, poll_until, string, ACCOUNT, SIGNED_REGION,
};

/// The variables Amazon ECS injects, spelled out here rather than imported from the service
/// crate: a wrong name in the implementation cannot make a row of this suite pass.
const EXECUTION_ENVIRONMENT_VARIABLE: &str = "AWS_EXECUTION_ENV";
const REGION_VARIABLE: &str = "AWS_REGION";
const DEFAULT_REGION_VARIABLE: &str = "AWS_DEFAULT_REGION";

/// The prefixes the container's program writes each reading under, one per variable, and the
/// line it writes once it has taken all three — which is what a row waits for.
const EXECUTION_ENVIRONMENT_LINE: &str = "EXEC=";
const REGION_LINE: &str = "REGION=";
const DEFAULT_REGION_LINE: &str = "DEFAULT=";
const DONE_LINE: &str = "read";

/// The execution environments the rows expect, as `AWS_ECS_` followed by the infrastructure.
const FARGATE_EXECUTION_ENVIRONMENT: &str = "AWS_ECS_FARGATE";
const EC2_EXECUTION_ENVIRONMENT: &str = "AWS_ECS_EC2";
const EXTERNAL_EXECUTION_ENVIRONMENT: &str = "AWS_ECS_EXTERNAL";

/// The two further Regions rows run in, beside the one the rest of this binary's suites run in:
/// Region codes of the AWS General Reference's Regions table, so what a row asserts is the
/// Region its own task was placed in rather than one constant.
const SECOND_REGION: &str = "eu-central-1";
const THIRD_REGION: &str = "ap-southeast-4";

/// The one container of every revision below.
const CONTAINER: &str = "app";

/// The image the containers start from: a release of the one public gallery this emulator
/// serves, which any principal may pull.
const IMAGE: &str = "public.ecr.aws/docker/library/busybox:1.36";

/// The log group every container delivers to, created through CloudWatch Logs' own API, and the
/// `awslogs-stream-prefix` the revisions configure — the first segment of every stream name.
const LOG_GROUP: &str = "/emulator/ecs/platform-environment";
const STREAM_PREFIX: &str = "ecs";

/// The task execution role the Fargate-compatible revisions name, which a revision delivering
/// through `awslogs` needs ("Fargate requires task definition to have execution role ARN to
/// support log driver awslogs"), with the managed policy AWS publishes for such a role.
const EXECUTION_ROLE: &str = "ecsPlatformEnvironmentExecutionRole";
const TASK_EXECUTION_POLICY: &str =
    "arn:aws:iam::aws:policy/service-role/AmazonECSTaskExecutionRolePolicy";

/// The service principal Amazon ECS assumes a task's roles as, and the action its trust policy
/// admits.
const ECS_TASKS_PRINCIPAL: &str = "ecs-tasks.amazonaws.com";
const ASSUME_ROLE: &str = "sts:AssumeRole";

/// The Fargate capacity provider every account holds in every Region, which one row places
/// through instead of naming a launch type ("When you use Fargate, the capacity providers are
/// FARGATE or FARGATE_SPOT").
const FARGATE_CAPACITY_PROVIDER: &str = "FARGATE";

/// The Amazon EC2 instance id the container instance of each Region registers under. One per
/// Region is enough: a container instance is registered INTO a cluster, so the same id in
/// another Region's cluster is another registration.
const CAPACITY_INSTANCE_ID: &str = "i-0c0ffee0c0ffee0c0";

/// The security group an `awsvpc` placement of this suite names, which the other `awsvpc`
/// suites of this binary name too: a group id of the account's own spelling, which Amazon VPC
/// holds no network for — so no group of another network is paired with the subnets below.
const AWSVPC_SECURITY_GROUP: &str = "sg-0123456789abcdef0";

/// The subnet an `awsvpc` placement in `region` names. A subnet is in ONE Availability Zone and
/// so in one Region, so a placement in one Region cannot use another Region's subnet: each
/// Region a row runs in has a subnet of its own ([`seed_subnets`] holds them).
fn subnet_of(region: &str) -> String {
    format!("subnet-0ecsplatformenv{}", region.replace('-', ""))
}

/// Those subnets, in the account's Amazon VPC records, each in an Availability Zone of its own
/// Region. Written into the Amazon EC2 service's own store, where Amazon VPC's records live, for
/// the reason the shared harness writes the subnets of this binary's other suites there: this
/// router mounts no Amazon EC2 endpoint to create them through, and the ids have to be the fixed
/// ones the placements name ([`crate::ecs_wire::seed_awsvpc_subnets`]).
fn seed_subnets(engine: &engine::InMemoryEngine) {
    let ec2 = service_com_amazonaws_ec2_amazonec2::state::service_state(engine)
        .expect("the shared engine carries the Amazon EC2 store");
    let mut store = ec2.lock();
    for region in regions() {
        let subnet_id = subnet_of(region);
        store.subnets.insert(
            subnet_id.clone(),
            service_com_amazonaws_ec2_amazonec2::ops::types::Subnet {
                subnet_id: Some(subnet_id),
                availability_zone: Some(format!("{region}a")),
                state: Some("available".to_string()),
                ..Default::default()
            },
        );
    }
}

/// The `networkConfiguration` an `awsvpc` placement in `region` carries: the subnet of that
/// Region and the shared security group.
fn network_configuration_in(region: &str) -> Value {
    json!({
        "awsvpcConfiguration": {
            "subnets": [subnet_of(region)],
            "securityGroups": [AWSVPC_SECURITY_GROUP],
        }
    })
}

/// WHERE one row's task runs, as the placement says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Placed {
    /// On Fargate, named outright by the launch type.
    FargateLaunchType,
    /// On Fargate, through the capacity provider that binds onto it.
    FargateCapacityProvider,
    /// On the capacity registered to the cluster, named by a launch type that runs there.
    Registered(&'static str),
    /// On nothing the placement names at all, which runs on the capacity registered to the
    /// cluster.
    Unstated,
}

impl Placed {
    /// Whether this placement runs the task on Fargate, which decides the SHAPE of the revision
    /// it runs: an `awsvpc` revision of a Fargate-compatible size, under an execution role.
    fn is_fargate(self) -> bool {
        matches!(
            self,
            Placed::FargateLaunchType | Placed::FargateCapacityProvider
        )
    }

    /// The `RunTask` members that say where the task runs, for a task placed in `region`.
    fn placement_members(self, region: &str) -> Value {
        match self {
            Placed::FargateLaunchType => json!({
                "launchType": "FARGATE",
                "networkConfiguration": network_configuration_in(region),
            }),
            Placed::FargateCapacityProvider => json!({
                "capacityProviderStrategy": [
                    { "capacityProvider": FARGATE_CAPACITY_PROVIDER, "weight": 1 },
                ],
                "networkConfiguration": network_configuration_in(region),
            }),
            Placed::Registered(launch_type) => json!({ "launchType": launch_type }),
            Placed::Unstated => json!({}),
        }
    }
}

/// What one row's container has to read for each of the three variables.
#[derive(Debug, Clone, Copy)]
struct Expected {
    execution_environment: &'static str,
    region: &'static str,
    default_region: &'static str,
}

/// One row: the Region the task is placed in, where it is placed, what the revision and the
/// launch spell of these names themselves, and what the container then reads.
struct Row {
    case: &'static str,
    region: &'static str,
    placed: Placed,
    /// `ContainerDefinition$environment` of the row's container, for a row whose revision sets
    /// one of these names itself.
    definition_environment: Option<fn() -> Value>,
    /// `RunTask$overrides.containerOverrides`, for a row whose launch overrides one of them.
    container_overrides: Option<fn() -> Value>,
    expected: Expected,
}

/// Every Region a row runs in, each of which gets its own cluster and, where a row needs it,
/// its own registered capacity.
fn regions() -> [&'static str; 3] {
    [SIGNED_REGION, SECOND_REGION, THIRD_REGION]
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            // The reported class: a Fargate task's container reads the Fargate execution
            // environment and the Region the task runs in.
            case: "a Fargate task placed by launch type",
            region: SIGNED_REGION,
            placed: Placed::FargateLaunchType,
            definition_environment: None,
            container_overrides: None,
            expected: Expected {
                execution_environment: FARGATE_EXECUTION_ENVIRONMENT,
                region: SIGNED_REGION,
                default_region: SIGNED_REGION,
            },
        },
        Row {
            // The same infrastructure reached the other way: the placement names a capacity
            // provider instead of a launch type, and the task still runs on Fargate.
            case: "a Fargate task placed through the Fargate capacity provider",
            region: SIGNED_REGION,
            placed: Placed::FargateCapacityProvider,
            definition_environment: None,
            container_overrides: None,
            expected: Expected {
                execution_environment: FARGATE_EXECUTION_ENVIRONMENT,
                region: SIGNED_REGION,
                default_region: SIGNED_REGION,
            },
        },
        Row {
            case: "a task on the Amazon EC2 capacity registered to the cluster",
            region: SIGNED_REGION,
            placed: Placed::Registered("EC2"),
            definition_environment: None,
            container_overrides: None,
            expected: Expected {
                execution_environment: EC2_EXECUTION_ENVIRONMENT,
                region: SIGNED_REGION,
                default_region: SIGNED_REGION,
            },
        },
        Row {
            case: "a task on an external instance registered to the cluster",
            region: SIGNED_REGION,
            placed: Placed::Registered("EXTERNAL"),
            definition_environment: None,
            container_overrides: None,
            expected: Expected {
                execution_environment: EXTERNAL_EXECUTION_ENVIRONMENT,
                region: SIGNED_REGION,
                default_region: SIGNED_REGION,
            },
        },
        Row {
            // A placement that names no infrastructure runs on the capacity registered to the
            // cluster, which is the Amazon EC2 execution environment.
            case: "a task whose placement names no infrastructure at all",
            region: SIGNED_REGION,
            placed: Placed::Unstated,
            definition_environment: None,
            container_overrides: None,
            expected: Expected {
                execution_environment: EC2_EXECUTION_ENVIRONMENT,
                region: SIGNED_REGION,
                default_region: SIGNED_REGION,
            },
        },
        Row {
            // The Region is the task's, not a constant: the same placement in another Region
            // reads that Region.
            case: "a task on registered capacity in another Region",
            region: SECOND_REGION,
            placed: Placed::Registered("EC2"),
            definition_environment: None,
            container_overrides: None,
            expected: Expected {
                execution_environment: EC2_EXECUTION_ENVIRONMENT,
                region: SECOND_REGION,
                default_region: SECOND_REGION,
            },
        },
        Row {
            case: "a Fargate task in a third Region",
            region: THIRD_REGION,
            placed: Placed::FargateLaunchType,
            definition_environment: None,
            container_overrides: None,
            expected: Expected {
                execution_environment: FARGATE_EXECUTION_ENVIRONMENT,
                region: THIRD_REGION,
                default_region: THIRD_REGION,
            },
        },
        Row {
            // The boundary: a revision that spells these names itself is what its process
            // sees, as for every other variable Amazon ECS injects.
            case: "a revision that sets all three names in its own environment",
            region: SIGNED_REGION,
            placed: Placed::Registered("EC2"),
            definition_environment: Some(|| {
                json!([
                    { "name": EXECUTION_ENVIRONMENT_VARIABLE, "value": "set-by-the-revision" },
                    { "name": REGION_VARIABLE, "value": "set-by-the-revision" },
                    { "name": DEFAULT_REGION_VARIABLE, "value": "set-by-the-revision" },
                ])
            }),
            container_overrides: None,
            expected: Expected {
                execution_environment: "set-by-the-revision",
                region: "set-by-the-revision",
                default_region: "set-by-the-revision",
            },
        },
        Row {
            // And an override of one of them is what the container's process sees for that
            // one, while the platform still supplies the two it does not name.
            case: "a launch that overrides one of the three",
            region: SIGNED_REGION,
            placed: Placed::FargateLaunchType,
            definition_environment: None,
            container_overrides: Some(|| {
                json!([{
                    "name": CONTAINER,
                    "environment": [
                        { "name": REGION_VARIABLE, "value": "set-by-the-launch" },
                    ],
                }])
            }),
            expected: Expected {
                execution_environment: FARGATE_EXECUTION_ENVIRONMENT,
                region: "set-by-the-launch",
                default_region: SIGNED_REGION,
            },
        },
    ]
}

/// Amazon ECS, IAM and CloudWatch Logs over ONE shared engine — the three services these
/// launches travel through — holding the Amazon VPC subnet an `awsvpc` placement names.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    seed_subnets(&engine);
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_ecs_amazonec2containerservicev20141113::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(engine),
    );
    router
}

/// One `awsJson1_1` call to Amazon ECS addressed to `region` — the Region the request is
/// signed for, and so the Region the resources it mints live in. The shared harness signs every
/// call for one Region ([`crate::ecs_wire`]); a suite whose rows span Regions says which.
async fn ecs_in(
    router: &MultiServiceRouter,
    region: &str,
    operation: &str,
    body: Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("ecs.{region}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header(
            "x-amz-target",
            format!("AmazonEC2ContainerServiceV20141113.{operation}"),
        )
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDECSTEST/20260101/{region}\
                 /ecs/aws4_request, SignedHeaders=host;x-amz-target, Signature=00"
            ),
        )
        .body(bytes::Bytes::from(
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

/// Such a call that must succeed, returning its body.
async fn ecs_ok(
    router: &MultiServiceRouter,
    region: &str,
    operation: &str,
    body: Value,
    case: &str,
) -> Value {
    let (status, parsed) = ecs_in(router, region, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected {operation} in {region} to answer 200, got {status} with \
         {parsed}"
    );
    parsed
}

/// The Amazon EC2 instance identity document the container instance of `region` registers
/// with, as the agent reads it off the instance: the Region it carries is the Region the
/// instance is in, which is the Region the registration is addressed to. The shared harness's
/// document names one Region ([`crate::ecs_wire::identity_document`]); a suite whose rows span
/// Regions says which.
fn identity_document_in(region: &str, instance_id: &str) -> String {
    json!({
        "accountId": ACCOUNT,
        "instanceId": instance_id,
        "region": region,
        "instanceType": "m5.large",
        "availabilityZone": format!("{region}a"),
    })
    .to_string()
}

/// The cluster of `region`, which every row placed in that Region runs in.
fn cluster_of(region: &str) -> String {
    format!("platformenv-{region}")
}

/// Create that cluster, register one container instance into it so a row placed on registered
/// capacity has somewhere to run, and associate the Fargate capacity provider with it so a row
/// may place through it.
async fn set_up_cluster(router: &MultiServiceRouter, region: &str) {
    let case = format!("the cluster of {region}");
    let case = case.as_str();
    let cluster = cluster_of(region);
    ecs_ok(
        router,
        region,
        "CreateCluster",
        json!({ "clusterName": &cluster }),
        case,
    )
    .await;
    ecs_ok(
        router,
        region,
        "RegisterContainerInstance",
        json!({
            "cluster": &cluster,
            "instanceIdentityDocument": identity_document_in(region, CAPACITY_INSTANCE_ID),
            "instanceIdentityDocumentSignature": identity_document_signature(),
        }),
        case,
    )
    .await;
    ecs_ok(
        router,
        region,
        "PutClusterCapacityProviders",
        json!({
            "cluster": &cluster,
            "capacityProviders": [FARGATE_CAPACITY_PROVIDER],
            "defaultCapacityProviderStrategy": [],
        }),
        case,
    )
    .await;
    // "Cluster attachments must be in UPDATE_COMPLETE or UPDATE_FAILED state before they can be
    // updated", so the association is waited for by its CONDITION before anything places
    // through the provider.
    poll_until(
        case,
        "the capacity-provider attachments update to land",
        || async {
            let body = ecs_ok(
                router,
                region,
                "DescribeClusters",
                json!({ "clusters": [&cluster], "include": ["ATTACHMENTS"] }),
                case,
            )
            .await;
            list(&body, "clusters", case)
                .into_iter()
                .next()
                .unwrap_or_else(|| panic!("case {case:?}: expected the cluster back, got {body}"))
        },
        |reported| reported["attachmentsStatus"] == json!("UPDATE_COMPLETE"),
    )
    .await;
}

/// Create the task execution role the Fargate-compatible revisions name, through IAM's OWN API,
/// and answer its ARN.
async fn create_execution_role(router: &MultiServiceRouter) -> String {
    let case = "the task execution role";
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": ECS_TASKS_PRINCIPAL },
            "Action": ASSUME_ROLE,
        }],
    })
    .to_string();
    iam(
        router,
        "CreateRole",
        &[
            ("RoleName", EXECUTION_ROLE.to_string()),
            ("AssumeRolePolicyDocument", trust),
        ],
        case,
    )
    .await;
    iam(
        router,
        "AttachRolePolicy",
        &[
            ("RoleName", EXECUTION_ROLE.to_string()),
            ("PolicyArn", TASK_EXECUTION_POLICY.to_string()),
        ],
        case,
    )
    .await;
    format!("arn:aws:iam::{ACCOUNT}:role/{EXECUTION_ROLE}")
}

/// The program every row's container runs: it echoes each of the three variables under its own
/// prefix and then the line that says it has read them all, so a reading of the empty string is
/// read as the empty string rather than as a line that never arrived.
fn reading_program() -> String {
    format!(
        "echo {EXECUTION_ENVIRONMENT_LINE}${EXECUTION_ENVIRONMENT_VARIABLE}; \
         echo {REGION_LINE}${REGION_VARIABLE}; \
         echo {DEFAULT_REGION_LINE}${DEFAULT_REGION_VARIABLE}; \
         echo {DONE_LINE}"
    )
}

/// Register one row's revision and place one task of it, answering the task's ARN.
async fn place(router: &MultiServiceRouter, index: usize, row: &Row, execution_role: &str) -> String {
    let case = row.case;
    let family = format!("platformenv{index}");
    let mut container = json!({
        "name": CONTAINER,
        "image": IMAGE,
        "essential": true,
        "memory": 256,
        "command": ["sh", "-c", reading_program()],
        "logConfiguration": {
            "logDriver": "awslogs",
            "options": {
                "awslogs-group": LOG_GROUP,
                "awslogs-stream-prefix": STREAM_PREFIX,
            },
        },
    });
    if let Some(environment) = row.definition_environment {
        container["environment"] = environment();
    }
    let mut revision = json!({
        "family": &family,
        "containerDefinitions": [container],
    });
    if row.placed.is_fargate() {
        revision["networkMode"] = json!("awsvpc");
        revision["requiresCompatibilities"] = json!(["FARGATE"]);
        revision["cpu"] = json!("256");
        revision["memory"] = json!("512");
        revision["executionRoleArn"] = json!(execution_role);
    }
    ecs_ok(router, row.region, "RegisterTaskDefinition", revision, case).await;
    let mut placement = json!({
        "cluster": cluster_of(row.region),
        "taskDefinition": &family,
        "count": 1,
    });
    if let Value::Object(members) = row.placed.placement_members(row.region) {
        for (member, value) in members {
            placement[member] = value;
        }
    }
    if let Some(overrides) = row.container_overrides {
        placement["overrides"] = json!({ "containerOverrides": overrides() });
    }
    let placed = ecs_ok(router, row.region, "RunTask", placement, case).await;
    assert!(
        list(&placed, "failures", case).is_empty(),
        "case {case:?}: expected the placement to report no failure, got {placed}"
    );
    let tasks = list(&placed, "tasks", case);
    assert_eq!(
        tasks.len(),
        1,
        "case {case:?}: expected RunTask to place one task, got {placed}"
    );
    string(&tasks[0], "taskArn", case)
}

/// The messages one stream holds, oldest first, and no lines at all for a stream nothing has
/// been delivered to yet. The log group is one store whatever Region delivers into it, so every
/// row's stream is read through the one reader.
async fn delivered_lines(router: &MultiServiceRouter, stream: &str) -> Vec<String> {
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
    if status != 200 {
        return Vec::new();
    }
    body["events"]
        .as_array()
        .map(|events| {
            events
                .iter()
                .filter_map(|event| event["message"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// What one row's container read, waited for until the line that says it has read everything is
/// among the lines delivered — the CONDITION rather than a span.
async fn readings(router: &MultiServiceRouter, task_arn: &str, case: &str) -> Vec<String> {
    let task_id = task_arn.rsplit('/').next().unwrap_or_default();
    let stream = format!("{STREAM_PREFIX}/{CONTAINER}/{task_id}");
    let settled = poll_until(
        case,
        "the container's program to deliver every reading it took to its own log stream",
        || async { json!({ "lines": delivered_lines(router, &stream).await }) },
        |body| {
            body["lines"]
                .as_array()
                .is_some_and(|lines| lines.iter().any(|line| line == DONE_LINE))
        },
    )
    .await;
    list(&settled, "lines", case)
        .iter()
        .filter_map(|line| line.as_str().map(str::to_string))
        .collect()
}

/// The value the reading written under `prefix` carries, and `None` when no line of this
/// container was written under it at all.
fn reading(lines: &[String], prefix: &str) -> Option<String> {
    lines
        .iter()
        .find_map(|line| line.strip_prefix(prefix).map(str::to_string))
}

/// RULE: a container Amazon ECS launched runs with the execution environment of the
/// infrastructure its task was placed on and with the Region that task runs in, under both
/// Region variables — unless the revision or the launch spells one of those names itself.
#[tokio::test]
async fn a_launched_container_runs_with_the_platform_environment_amazon_ecs_injects() {
    let router = emulator();
    let (status, created) = logs(
        &router,
        "CreateLogGroup",
        json!({ "logGroupName": LOG_GROUP }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: CreateLogGroup must answer 200, got {status} with {created}"
    );
    for region in regions() {
        set_up_cluster(&router, region).await;
    }
    let execution_role = create_execution_role(&router).await;

    // Every row's task is placed up front, so the clock-owed start of each runs beside the
    // others rather than one row's after another's.
    let rows = rows();
    let mut placed: Vec<String> = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        placed.push(place(&router, index, row, &execution_role).await);
    }

    for (row, task_arn) in rows.iter().zip(&placed) {
        let case = row.case;
        let lines = readings(&router, task_arn, case).await;
        for (prefix, expected) in [
            (EXECUTION_ENVIRONMENT_LINE, row.expected.execution_environment),
            (REGION_LINE, row.expected.region),
            (DEFAULT_REGION_LINE, row.expected.default_region),
        ] {
            let read = reading(&lines, prefix);
            assert_eq!(
                read.as_deref(),
                Some(expected),
                "case {case:?}: expected the container to read {prefix}{expected}, got \
                 {read:?} among {lines:?}"
            );
        }
    }
}
